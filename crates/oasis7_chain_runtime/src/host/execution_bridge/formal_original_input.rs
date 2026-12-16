//! Read a certificate candidate from one already qualified profile 2 record.
//! The signed input is evidence of submission only. Never join Node action IDs
//! to locally allocated World action IDs or infer execution from a match.
use super::{
    ArtifactObject, ArtifactRole, FormalCandidateMaterialV1, FormalExecutionManifestV1,
    ReleaseSecurityPolicy, World, compute_consensus_action_root,
};
use oasis7_proto::cbor_decode_preflight::{
    CborPreflightErrorV1, CborPreflightWorkV1, preflight_definite_cbor_v1,
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation, ReservedValue};
use oasis7_runtime::{
    Action, GovernanceFinalityCertificate, ObserverLoadError, ObserverReadLimits,
};
use oasis7_world_service::{
    consensus_action_payload::{
        ConsensusActionPayloadBody, decode_consensus_action_payload_envelope,
    },
    formal_read_error::{FormalReadError, FormalReadResult as Read},
};
use serde::{
    Deserialize,
    de::{SeqAccess, Visitor},
};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Commitment {
    pub byte_length: usize,
    pub sha256: [u8; 32],
}

#[derive(Clone, Copy)]
pub(crate) struct Query<'a> {
    pub expected: Option<Commitment>,
    pub actions: usize,
    pub per_payload: usize,
    pub total_payload: usize,
    pub certificate_bytes: usize,
    pub scan_bytes: u64,
    pub memory: &'a MemoryBudget,
}

#[derive(Debug)]
pub(crate) struct Match {
    pub position: u64,
    pub action_index: usize,
    pub node_action_id: u64,
    pub certificate: ReservedValue<Vec<u8>>,
    // Projected from the same decoded payload that produced certificate.
    // Preserve the legacy input-only query even for a non-digest string.
    pub proposal: Option<ProposalClaim>,
}

#[derive(Debug)]
pub(crate) struct ProposalClaim {
    pub id: u64,
    pub approved_hash: [u8; 64],
    pub finality: Finality,
}

// An in-memory comparison key only. Lengths separate arbitrary signer IDs,
// including IDs containing separators. Preserve order and duplicates.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Finality {
    pub height: u64,
    pub minimum: u16,
    pub signers: [u8; 32],
}

pub(crate) fn signer_digest<'a, E>(
    ids: impl Iterator<Item = &'a String>,
    mut check: impl FnMut() -> Result<(), E>,
) -> Result<[u8; 32], E> {
    let mut hash = Sha256::new();
    for id in ids {
        check()?;
        hash.update((id.len() as u64).to_be_bytes());
        for chunk in id.as_bytes().chunks(8192) {
            check()?;
            hash.update(chunk);
        }
    }
    check()?;
    Ok(hash.finalize().into())
}

struct EncodedCertificate {
    bytes: Vec<u8>,
    proposal: Option<ProposalClaim>,
}

fn unavailable(reason: &str) -> FormalReadError {
    FormalReadError::HistoryUnavailable(format!("HistoryUnavailable: original input {reason}"))
}
fn invalid(reason: &str) -> FormalReadError {
    FormalReadError::Integrity(format!("original input: {reason}"))
}

enum Layer {
    ActionList,
    Payload,
}

impl Query<'_> {
    pub(crate) fn required_commitment(&self) -> Read<Commitment> {
        let expected = self
            .expected
            .ok_or_else(|| unavailable("no independent commitment"))?;
        if expected.byte_length == 0 {
            return Err(invalid("empty commitment"));
        }
        if expected.byte_length > self.certificate_bytes {
            return Err(unavailable("certificate limit"));
        }
        Ok(expected)
    }

    // A conservative admission estimate for typed DTOs, temporary CBOR values
    // and re-encoding, plus fixed codec scratch. This is not an exact Stage S1
    // allocation charge. Observer limits independently gate declared lengths.
    fn preflight(
        &self,
        layer: Layer,
        bytes: &[u8],
        work: &mut CborPreflightWorkV1,
        check: &impl Fn() -> Read<()>,
    ) -> Read<MemoryReservation> {
        let mut interrupted = None;
        preflight_definite_cbor_v1(bytes, work, || {
            interrupted = check().err();
            interrupted.is_some()
        })
        .map_err(|error| match error {
            CborPreflightErrorV1::Invalid => invalid("invalid definite CBOR"),
            CborPreflightErrorV1::Cancelled => {
                interrupted.unwrap_or_else(|| unavailable("scan interrupted"))
            }
            CborPreflightErrorV1::ResourceLimited => unavailable("scan limit"),
        })?;
        let size = bytes
            .len()
            .checked_mul(256)
            .and_then(|n| n.checked_add(1 << 20))
            .ok_or_else(|| unavailable("decoder size overflow"))?;
        let scratch = self
            .memory
            .reserve(size, MemoryClass::Ordinary)
            .map_err(|_| unavailable("decoder memory limit"))?;
        let defaults = ObserverReadLimits::default();
        // Observer prices generic sequence entries at WorldEvent width.
        // Keep its original ceiling for both signed copies of the action list:
        // we separately stream and count every u8 before owning either list.
        // The enclosed action itself still gets the tighter container limit.
        let limits = match layer {
            Layer::ActionList => defaults,
            Layer::Payload => ObserverReadLimits {
                max_single_allocation_bytes: size.min(defaults.max_single_allocation_bytes),
                max_total_bytes: size.min(defaults.max_total_bytes),
                ..defaults
            },
        };
        World::validate_offline_cbor_budget(bytes, limits).map_err(|error| match error {
            ObserverLoadError::ResourceLimited | ObserverLoadError::Cancelled => {
                unavailable("CBOR preflight limit")
            }
            _ => invalid("malformed CBOR"),
        })?;
        Ok(scratch)
    }
}

// Count both signed copies independently before decoding any owned action.
// No Vec is allocated from an untrusted action or payload size hint.
#[derive(Deserialize)]
struct Layout {
    continuation: Decision,
}
#[derive(Deserialize)]
struct Decision {
    context: Context,
}
#[derive(Deserialize)]
struct Context {
    committed_actions: Batch,
}
#[derive(Deserialize)]
struct Entry {
    payload_cbor: Length,
}
struct Length(usize);
#[derive(Default, PartialEq)]
struct Batch {
    count: usize,
    maximum: usize,
    total: usize,
}

impl<'de> Deserialize<'de> for Length {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Bytes;
        impl<'de> Visitor<'de> for Bytes {
            type Value = Length;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("payload byte sequence")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Length, A::Error> {
                let mut n = 0;
                while seq.next_element::<u8>()?.is_some() {
                    n += 1;
                }
                Ok(Length(n))
            }
        }
        d.deserialize_seq(Bytes)
    }
}

impl<'de> Deserialize<'de> for Batch {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Entries;
        impl<'de> Visitor<'de> for Entries {
            type Value = Batch;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("committed actions")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Batch, A::Error> {
                let mut batch = Batch::default();
                // Counts cannot exceed the size of the bounded definite CBOR.
                while let Some(action) = seq.next_element::<Entry>()? {
                    batch.count += 1;
                    batch.maximum = batch.maximum.max(action.payload_cbor.0);
                    batch.total += action.payload_cbor.0;
                }
                Ok(batch)
            }
        }
        d.deserialize_seq(Entries)
    }
}

#[path = "formal_original_projection.rs"]
pub(crate) mod projection;

fn check_manifest(
    manifest: &FormalExecutionManifestV1,
    candidate: &FormalCandidateMaterialV1,
    object: &ArtifactObject,
    release: &ReleaseSecurityPolicy,
    check: &impl Fn() -> Read<()>,
) -> Read<()> {
    let body = &candidate
        .frozen
        .as_ref()
        .ok_or_else(|| unavailable("missing Frozen"))?
        .reservation
        .body;
    let frozen = candidate
        .frozen_material
        .as_ref()
        .ok_or_else(|| unavailable("missing Frozen material"))?;
    let native = frozen.roots.get(&ArtifactRole::NativeExecutionEnvironment);
    match (
        body.schema_version,
        manifest.schema_version,
        manifest.domain.as_str(),
        native,
    ) {
        (2, 1, "oasis7.formal.execution_input.v1", None)
        | (3, 2, "oasis7.formal.execution_input.v2", Some(_)) => {}
        _ => return Err(invalid("unsupported Frozen and manifest version pair")),
    }
    let record = &candidate.candidate.record;
    let transition = manifest
        .durable_set_transition
        .as_ref()
        .map(|t| t.body.digest())
        .transpose()
        .map_err(|_| invalid("transition digest"))?;
    let schema = match (native.is_some(), transition.is_some()) {
        (false, false) => 3,
        (false, true) => 4,
        (true, false) => 5,
        (true, true) => 6,
    };
    if record.schema_version != schema
        || record.durable_set_transition_digest != transition
        || record
            .artifact_roots
            .get(&ArtifactRole::NativeExecutionEnvironment)
            != native
    {
        return Err(invalid("published version, native root or transition"));
    }
    let expected_refs = manifest
        .artifact_roots
        .values()
        .collect::<std::collections::BTreeSet<_>>();
    if manifest.native_environment_ref.as_ref() != native
        || manifest
            .artifact_roots
            .contains_key(&ArtifactRole::ExecutionManifest)
        || manifest.artifact_roots.len() + 1 != frozen.roots.len()
        || manifest
            .artifact_roots
            .iter()
            .any(|(k, v)| frozen.roots.get(k) != Some(v))
        || !expected_refs.into_iter().eq(object.references.iter())
        || manifest.parent != body.parent
        || manifest.world != body.world
        || manifest.authority_id != body.authority_id
        || manifest.activation_ref != body.activation_ref
        || manifest.business_tree.is_none()
        || manifest.parent_qualified.as_ref().is_none_or(|proof| {
            proof.decision.record.position != body.parent.position
                || proof.decision.record.record_id().ok().as_ref() != Some(&body.parent.record_id)
        })
    {
        return Err(invalid("execution manifest context or role references"));
    }
    // Reproduce the historical preimage, without consulting the local binary.
    let policy = projection::digest(
        &(
            "oasis7.formal.execution_policy.v1",
            &manifest.execution_policy_cbor,
            &manifest.executable_digest,
            release,
        ),
        check,
    )?;
    if &manifest.release_security_policy != release
        || manifest.execution_policy_digest != body.execution_policy_digest
        || policy.to_hex().as_str() != body.execution_policy_digest
    {
        return Err(invalid("original execution policy"));
    }
    Ok(())
}

fn module_certificate(action: &Action) -> Option<&GovernanceFinalityCertificate> {
    match action {
        Action::InstallModuleFromArtifactWithFinality {
            finality_certificate,
            ..
        }
        | Action::InstallModuleToTargetFromArtifactWithFinality {
            finality_certificate,
            ..
        }
        | Action::UpgradeModuleFromArtifactWithFinality {
            finality_certificate,
            ..
        }
        | Action::ModuleReleaseApplyWithFinality {
            finality_certificate,
            ..
        }
        | Action::RollbackModuleInstanceWithFinality {
            finality_certificate,
            ..
        } => Some(finality_certificate),
        _ => None,
    }
}

fn certificate_bytes(
    payload: &[u8],
    limit: usize,
    check: &impl Fn() -> Read<()>,
) -> Read<Option<EncodedCertificate>> {
    let envelope = decode_consensus_action_payload_envelope(payload)
        .map_err(|_| invalid("action payload envelope"))?;
    oasis7_client_api::consensus_action_wire::validate_committed_payload_metadata_v1(&envelope)
        .map_err(|_| invalid("committed action metadata"))?;
    // The production decoder also accepts bare legacy actions. Require the
    // original complete envelope, with no defaults or ignored fields added.
    projection::exact(&envelope, payload, check, || {
        invalid("non-exact action envelope")
    })?;
    let ConsensusActionPayloadBody::RuntimeAction { action } = &envelope.body else {
        return Err(unavailable("unsupported non-runtime action"));
    };
    let Some(cert) = module_certificate(action) else {
        return Ok(None);
    };
    if cert.signatures.is_empty()
        || cert.signatures.iter().any(|(signer, signature)| {
            signer.is_empty()
                || signature
                    .strip_prefix(GovernanceFinalityCertificate::SIGNATURE_PREFIX_ED25519_V1)
                    .is_none_or(|s| s.len() != 128 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
        })
    {
        return Err(invalid("missing or malformed signature material"));
    }
    let bytes = oasis7_wasm_abi::encode_canonical_cbor(cert)
        .map_err(|_| invalid("certificate encoding"))?;
    if bytes.len() > limit {
        return Err(unavailable("certificate byte limit"));
    }
    let signers = signer_digest(cert.signatures.keys(), check)?;
    let proposal = cert
        .manifest_hash
        .as_bytes()
        .try_into()
        .ok()
        .map(|approved_hash| ProposalClaim {
            id: cert.proposal_id,
            approved_hash,
            finality: Finality {
                height: cert.consensus_height,
                minimum: cert.effective_min_unique_signers(),
                signers,
            },
        });
    Ok(Some(EncodedCertificate { bytes, proposal }))
}

// The caller has already verified the Frozen and publication objects and
// checked equality of their roots and references at the selected position.
pub(crate) fn lookup(
    candidate: &FormalCandidateMaterialV1,
    manifest: &ArtifactObject,
    input: &ArtifactObject,
    native: Option<&ArtifactObject>,
    release: &ReleaseSecurityPolicy,
    query: &Query<'_>,
    check: impl Fn() -> Read<()>,
) -> Read<Match> {
    let mut work = query.scan_budget();
    lookup_with_scan(
        candidate,
        manifest,
        input,
        native,
        release,
        (query, &mut work),
        check,
    )
}

impl Query<'_> {
    pub(crate) fn scan_budget(&self) -> CborPreflightWorkV1 {
        CborPreflightWorkV1 {
            bytes_remaining: self.scan_bytes,
            values_remaining: self.scan_bytes,
            max_depth: 64,
        }
    }
}

/// The certificate alone does not identify the enclosing request. Borrow
/// the exact Node fields only during the existing, preflighted traversal.
#[derive(Clone, Copy)]
pub(crate) struct Submission<'a> {
    pub action_index: usize,
    pub node_action_id: u64,
    pub certificate: Commitment,
    pub submitter: &'a str,
    pub payload_cbor: &'a [u8],
}

impl Submission<'_> {
    pub(crate) fn matches(
        &self,
        other: Submission<'_>,
        check: impl Fn() -> Read<()>,
    ) -> Read<bool> {
        check()?;
        if self.action_index != other.action_index
            || self.node_action_id != other.node_action_id
            || self.certificate != other.certificate
        {
            return Ok(false);
        }
        for (a, b) in [
            (self.submitter.as_bytes(), other.submitter.as_bytes()),
            (self.payload_cbor, other.payload_cbor),
        ] {
            if a.len() != b.len() {
                return Ok(false);
            }
            for (left, right) in a.chunks(8192).zip(b.chunks(8192)) {
                check()?;
                if left != right {
                    return Ok(false);
                }
            }
        }
        check()?;
        Ok(true)
    }
}

/// A series shares one scan budget, including repeated reads of a single
/// action list when the same step contains several publications.
pub(crate) fn lookup_with_scan(
    candidate: &FormalCandidateMaterialV1,
    manifest: &ArtifactObject,
    input: &ArtifactObject,
    native: Option<&ArtifactObject>,
    release: &ReleaseSecurityPolicy,
    (query, work): (&Query<'_>, &mut CborPreflightWorkV1),
    check: impl Fn() -> Read<()>,
) -> Read<Match> {
    scan_submissions(
        candidate,
        (manifest, input, native),
        release,
        (query, work),
        check,
        None,
    )?
    .ok_or_else(|| unavailable("missing certificate"))
}

pub(crate) type SubmissionVisitor<'a> = dyn FnMut(Submission<'_>) -> Read<()> + 'a;

// A visitor can inspect the complete stream in Node order during the
// first lookup, or alone on steps without a publication. No callback
// receives a certificate allocation or a grant to dispatch an action.
pub(crate) fn scan_submissions(
    candidate: &FormalCandidateMaterialV1,
    (manifest, input, native): (&ArtifactObject, &ArtifactObject, Option<&ArtifactObject>),
    release: &ReleaseSecurityPolicy,
    (query, work): (&Query<'_>, &mut CborPreflightWorkV1),
    check: impl Fn() -> Read<()>,
    mut visit: Option<&mut SubmissionVisitor<'_>>,
) -> Read<Option<Match>> {
    check()?;
    let commitment = if visit.is_some() && query.expected.is_none() {
        None
    } else {
        Some(query.required_commitment()?)
    };
    let record = &candidate.candidate.record;
    if manifest.content_hash != record.runtime_manifest_digest
        || input.content_hash != record.payload_digest
        || !input.references.is_empty()
    {
        return Err(invalid("formal role binding"));
    }
    let batch: Batch = {
        let _input = query.preflight(Layer::ActionList, &input.bytes, work, &check)?;
        serde_cbor::from_slice(&input.bytes).map_err(|_| invalid("input action layout"))?
    };
    if batch.count > query.actions
        || batch.maximum > query.per_payload
        || batch.total > query.total_payload
    {
        return Err(unavailable("action count or payload limit"));
    }
    let _scratch = query.preflight(Layer::ActionList, &manifest.bytes, work, &check)?;
    let layout: Layout =
        serde_cbor::from_slice(&manifest.bytes).map_err(|_| invalid("manifest layout"))?;
    if layout.continuation.context.committed_actions != batch {
        return Err(invalid("original action layout mismatch"));
    }
    check()?;
    let decoded: FormalExecutionManifestV1 =
        serde_cbor::from_slice(&manifest.bytes).map_err(|_| invalid("execution manifest"))?;
    projection::exact(&decoded, &manifest.bytes, &check, || {
        invalid("non-exact execution manifest")
    })?;
    check_manifest(&decoded, candidate, manifest, release, &check)?;
    if native.map(|object| &object.content_hash) != decoded.native_environment_ref.as_ref() {
        return Err(invalid("native descriptor role"));
    }
    if let Some(descriptor) = native {
        use oasis7_formal_protocol::native_environment::{
            NativeEnvironmentRole, NativeExecutionEnvironmentV1,
        };
        let _descriptor = query.preflight(Layer::Payload, &descriptor.bytes, work, &check)?;
        let environment = NativeExecutionEnvironmentV1::decode(&descriptor.bytes)
            .map_err(|_| invalid("native descriptor"))?;
        if !descriptor.references.is_empty()
            || !environment.components.iter().any(|component| {
                component.role == NativeEnvironmentRole::Executable
                    && component.content_digest == decoded.executable_digest
            })
        {
            return Err(invalid("original native executable"));
        }
    }
    check()?;
    let continuation = &decoded.continuation;
    let context = &continuation.context;
    let actions = &context.committed_actions;
    if continuation.schema_version != 1
        || context.world_id != record.world.world_id
        || context.node_id != context.proposer_id
        || continuation.predecessor_execution_state_root.as_ref() != Some(&record.before_state_root)
        || continuation.predecessor_execution_height != continuation.predecessor_committed_height
        || continuation.predecessor_committed_height.checked_add(1) != Some(context.height)
        || continuation.reserved_action_bytes != batch.total
    {
        return Err(invalid("continuation, request or original input mismatch"));
    }
    projection::exact(actions, &input.bytes, &check, || {
        invalid("continuation, request or original input mismatch")
    })?;
    let request = projection::digest(
        &("oasis7.formal.node_request.v1", &record.world, continuation),
        &check,
    )?;
    if request.to_hex().as_str() != record.request_digest {
        return Err(invalid("continuation, request or original input mismatch"));
    }
    check()?;
    // Production v2 recomputes each payload hash and enforces strict Node IDs.
    let root =
        compute_consensus_action_root(actions).map_err(|_| invalid("action order or payload"))?;
    if context.action_root != root || record.action_root != root {
        return Err(invalid("action root"));
    }
    let mut matched = None;
    let mut present = false;
    for (index, action) in actions.iter().enumerate() {
        check()?;
        let _payload = query.preflight(Layer::Payload, &action.payload_cbor, work, &check)?;
        check()?;
        let Some(EncodedCertificate { bytes, proposal }) =
            certificate_bytes(&action.payload_cbor, query.certificate_bytes, &check)?
        else {
            continue;
        };
        present = true;
        if visit.is_none() && commitment.is_some_and(|c| bytes.len() != c.byte_length) {
            continue;
        }
        let mut digest = Sha256::new();
        for chunk in bytes.chunks(8192) {
            check()?;
            digest.update(chunk);
        }
        let sha256: [u8; 32] = digest.finalize().into();
        let certificate = Commitment {
            byte_length: bytes.len(),
            sha256,
        };
        if let Some(visitor) = &mut visit {
            visitor(Submission {
                action_index: index,
                node_action_id: action.action_id,
                certificate,
                submitter: &action.submitter_player_id,
                payload_cbor: &action.payload_cbor,
            })?;
        }
        if Some(certificate) != commitment {
            continue;
        }
        if matched.is_some() {
            return Err(invalid("ambiguous certificate commitment"));
        }
        let storage = query
            .memory
            .reserve(bytes.capacity(), MemoryClass::Ordinary)
            .map_err(|_| unavailable("result memory limit"))?;
        matched = Some(Match {
            position: record.position,
            action_index: index,
            node_action_id: action.action_id,
            certificate: storage.retain(bytes),
            proposal,
        });
    }
    check()?;
    if commitment.is_none() {
        return Ok(None);
    }
    matched.map(Some).ok_or_else(|| {
        if present {
            invalid("certificate commitment mismatch")
        } else {
            unavailable("no module WithFinality certificate")
        }
    })
}

#[test]
fn original_input_preflights_byte_sequences_without_owning_payloads() {
    let bytes = serde_cbor::to_vec(&vec![0u8; 900]).unwrap();
    assert_eq!(serde_cbor::from_slice::<Length>(&bytes).unwrap().0, 900);
    for invalid in [-1i32, 256] {
        let bad = serde_cbor::to_vec(&[0, invalid]).unwrap();
        assert!(serde_cbor::from_slice::<Length>(&bad).is_err());
    }
}

#[test]
fn original_envelope_comparison_rejects_bare_actions_and_propagates_cancellation() {
    use oasis7_world_service::consensus_action_payload::{
        ConsensusActionPayloadEnvelope, encode_consensus_action_payload,
    };
    let action = Action::QueryObservation {
        agent_id: "observer".into(),
    };
    let bare = serde_cbor::to_vec(&action).unwrap();
    let envelope = ConsensusActionPayloadEnvelope::from_runtime_action(action);
    let original = encode_consensus_action_payload(&envelope).unwrap();
    assert!(matches!(
        certificate_bytes(&original, 0, &|| Ok(())),
        Ok(None)
    ));
    assert!(matches!(
        certificate_bytes(&bare, 0, &|| Ok(())),
        Err(error) if error == invalid("non-exact action envelope")
    ));
    let calls = std::cell::Cell::new(0);
    let check = || {
        calls.set(calls.get() + 1);
        if calls.get() == 2 {
            return Err(unavailable("cancelled"));
        }
        Ok(())
    };
    assert!(matches!(
        certificate_bytes(&original, 0, &check),
        Err(error) if error == unavailable("cancelled")
    ));
    assert_eq!(calls.get(), 2);
}
