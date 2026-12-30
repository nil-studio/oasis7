//! Formal candidate record assembly, verification, and writer signing.
use super::*;

/// Encode an actual executed result under the original formal reservation.
/// Canonical output identity excludes all receipts and finalizer envelopes.
pub(in super::super) struct FormalRetainedExecutionOutputs {
    pub participant: Option<Box<oasis7_runtime::service_admission::participant_handover::transaction::retained::Evidence>>,
    pub new_results: Vec<oasis7_world_service::CanonicalIntentResultV1>,
    pub event_root: String,
    pub unpruned_journal: oasis7_runtime::Journal,
    pub journal_cursors: Vec<(u64, u64)>,
    pub delta:
        Option<oasis7_distfs::controlled_authority::formal::business_index::BusinessIndexDeltaV1>,
}
#[expect(
    clippy::too_many_arguments,
    reason = "Candidate construction receives exact execution outputs and authenticated inputs from separate verified stages."
)]
pub(in super::super) fn candidate_with_business_reader(
    frozen: &ExecutableFormalFrozenV1,
    authority: &VerifiedAuthorityV1,
    parent: &VerifiedFormalCommitV1,
    after_world: &World,
    record: &ExecutionBridgeRecord,
    effect: &ExecutionExternalEffectMaterialization,
    writer: &SigningKey,
    business_reader: &impl oasis7_distfs::controlled_authority::formal::business_index::BusinessIndexNodeReader,
    retained_outputs: Option<&FormalRetainedExecutionOutputs>,
    recovery: Option<&VerifiedRecovery>,
    verified_snapshot: &VerifiedFrozenSnapshot<'_>,
) -> Result<FormalCandidateMaterialV1, String> {
    if (authority.definition().profile_version == 2) != retained_outputs.is_some() {
        return Err("formal profile 2 requires pre-prune actual execution outputs".into());
    }
    let signing_authority = if let Some(recovery) = recovery {
        if recovery.original_authority().definition() != authority.definition()
            || recovery.original_authority().policy() != authority.policy()
            || recovery.original_authority().activation_ref() != authority.activation_ref()
            || recovery.body().sealed_cut != parent.head()
        {
            return Err("formal replay original authority/cut mismatch".into());
        }
        recovery.successor()
    } else {
        authority
    };
    if hex::encode(writer.verifying_key().as_bytes())
        != signing_authority.definition().writer_public_key
    {
        return Err("formal candidate original writer key mismatch".into());
    }
    let (before_world, continuation) = restore_executable(
        frozen,
        authority,
        parent,
        Some(after_world),
        None,
        None,
        verified_snapshot,
    )?;
    let manifest: FormalExecutionManifestV1 =
        capture::decode_role(frozen.material(), ArtifactRole::ExecutionManifest)?;
    if recovery.is_some() && manifest.durable_set_transition.is_some() {
        return Err(
            "healthy durable-set transition cannot be combined with recovery replay".into(),
        );
    }
    let transition_digest = manifest
        .durable_set_transition
        .as_ref()
        .map(|transition| verify_durable_set_transition_arm(transition, authority, parent))
        .transpose()?;
    if let Some(outputs) = retained_outputs {
        if outputs.participant.is_some()
            != super::super::driver_replicated_input::has_participant_batch(&continuation.context)?
        {
            return Err("missing or unexpected participant execution evidence".into());
        }
        oasis7_runtime::service_admission::participant_handover::transaction::retained::check_output(
            &before_world, after_world, &outputs.unpruned_journal,
            &frozen.input().body.request_digest, outputs.participant.as_deref(),
        )?;
    } else {
        #[cfg(unix)]
        super::super::formal_writer::check_live_output(
            &before_world,
            after_world,
            after_world.journal(),
        )?;
    }
    let before_bytes = super::super::snapshot_to_cbor(&before_world.snapshot())?;
    let before_journal_bytes = super::super::journal_to_cbor(before_world.journal())?;
    let after_bytes = super::super::snapshot_to_cbor(&after_world.snapshot())?;
    let after_journal_bytes = super::super::journal_to_cbor(after_world.journal())?;
    let previous_block = continuation
        .predecessor_execution_block_hash
        .as_deref()
        .ok_or("formal original business execution predecessor missing")?;
    let world = &authority.definition().world;
    let transition = super::super::controlled_live_package::ActualTransition {
        continuation: &continuation,
        predecessor_execution_block_hash: previous_block,
        before_snapshot_bytes: &before_bytes,
        before_journal_bytes: &before_journal_bytes,
        after_snapshot_bytes: &after_bytes,
        after_journal_bytes: &after_journal_bytes,
        record,
        effect,
        release_policy: &manifest.release_security_policy,
    };
    let (before, after) = if let Some(outputs) = retained_outputs {
        let full = &outputs.unpruned_journal.events;
        let hot = &after_world.journal().events;
        if full.len() != outputs.journal_cursors.len()
            || hot.len() > full.len()
            || full[full.len() - hot.len()..] != *hot
        {
            return Err("formal pruned journal differs from actual execution outputs".into());
        }
        let removed = full.len() - hot.len();
        let prefix = outputs.journal_cursors[..removed]
            .iter()
            .copied()
            .zip(full[..removed].iter().cloned())
            .collect::<Vec<_>>();
        after_world
            .verify_formal_archived_journal_prefix(&prefix)
            .map_err(|error| error.to_string())?;
        let predecessor: Journal =
            oasis7_world_state::codec::journal_from_cbor(&before_journal_bytes)
                .map_err(|error| error.to_string())?;
        if full.len() < predecessor.events.len()
            || full[..predecessor.events.len()] != predecessor.events
            || outputs.event_root != blake3_hex(&to_cbor(&full[predecessor.events.len()..])?)
        {
            return Err("formal event root differs from actual pre-prune journal suffix".into());
        }
        super::super::controlled_live_package::validate_formal_transition(
            &world.world_id,
            &world.chain_id,
            &world.genesis_digest,
            transition,
            &outputs.unpruned_journal,
            &before_world,
            after_world,
        )?
    } else {
        super::super::controlled_live_package::validate_transition(
            &world.world_id,
            &world.chain_id,
            &world.genesis_digest,
            transition,
        )?
    };
    let (canonical, material) = assemble_record(
        frozen.material(),
        &frozen.input().body,
        authority,
        &before_world,
        after_world,
        &before,
        &after,
        after_bytes,
        after_journal_bytes,
        record,
        effect,
        &manifest,
        transition_digest,
        business_reader,
        retained_outputs,
    )?;
    sign_candidate(
        frozen, authority, parent, writer, recovery, canonical, material,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "Both executors share the same canonical artifact builder. Keep typed inputs separate from verified bytes."
)]
pub(in super::super) fn assemble_record(
    original: &ClosedRecord,
    body: &FormalFrozenBodyV1,
    authority: &VerifiedAuthorityV1,
    before_world: &World,
    after_world: &World,
    before: &Snapshot,
    after: &Snapshot,
    after_bytes: Vec<u8>,
    after_journal_bytes: Vec<u8>,
    record: &ExecutionBridgeRecord,
    effect: &ExecutionExternalEffectMaterialization,
    manifest: &FormalExecutionManifestV1,
    transition_digest: Option<String>,
    business_reader: &impl oasis7_distfs::controlled_authority::formal::business_index::BusinessIndexNodeReader,
    retained_outputs: Option<&FormalRetainedExecutionOutputs>,
) -> Result<(CanonicalRecordV1, ClosedRecord), String> {
    let mut objects = original
        .objects
        .iter()
        .map(|object| (object.content_hash.clone(), object.clone()))
        .collect::<BTreeMap<_, _>>();
    let mut roots = original.roots.clone();
    let state_root = blake3_hex(&after_bytes);
    let snapshot = super::super::formal_snapshot::append(
        &mut objects,
        original,
        &before_world.snapshot(),
        &after_world.snapshot(),
        after_bytes,
    )?;
    let journal = insert(&mut objects, after_journal_bytes, vec![]);
    let effect_ref = insert(&mut objects, to_cbor(effect)?, vec![]);
    let result = insert(
        &mut objects,
        to_cbor(record)?,
        vec![snapshot.clone(), journal.clone(), effect_ref.clone()],
    );
    let nonce = insert(
        &mut objects,
        to_cbor((
            "oasis7.formal.nonce_state.v1",
            &after.capability_nonce_records,
            &after.capability_revocation_state.world_service_results,
            &after.state.authenticated_collect_data_last_nonces,
            &after.state.agent_intent_ledger,
        ))?,
        vec![],
    );
    let outbox = insert(
        &mut objects,
        to_cbor((&after.pending_effects, &after.inflight_effects))?,
        vec![effect_ref],
    );
    let rules = insert(
        &mut objects,
        to_cbor((
            &before.manifest,
            &after.manifest,
            &before.policies,
            &after.policies,
            &manifest.release_security_policy,
        ))?,
        vec![],
    );
    let mut wasm_refs = BTreeMap::new();
    for (hash, bytes) in before
        .module_artifact_bytes
        .iter()
        .chain(after.module_artifact_bytes.iter())
    {
        wasm_refs.insert(hash.clone(), insert(&mut objects, bytes.clone(), vec![]));
    }
    let wasm = insert(
        &mut objects,
        to_cbor((&before.module_registry, &after.module_registry, &wasm_refs))?,
        wasm_refs.values().cloned().collect(),
    );
    roots.extend([
        (ArtifactRole::Snapshot, snapshot.clone()),
        (ArtifactRole::Journal, journal),
        (ArtifactRole::Result, result.clone()),
        (ArtifactRole::NonceIndex, nonce),
        (ArtifactRole::EffectOutbox, outbox),
        (ArtifactRole::Rules, rules),
        (ArtifactRole::Wasm, wasm),
    ]);
    let mut material = ClosedRecord {
        payload_digest: original.payload_digest.clone(),
        before_state_root: body.pre_state_root.clone(),
        after_state_root: state_root.clone(),
        roots: roots.clone(),
        objects: objects.into_values().collect(),
    };
    material.validate().map_err(|e| e.to_string())?;
    capture::validate_package_budget(&to_cbor(&material)?)?;
    let governing = after_world
        .current_cognition_runtime_binding()
        .map_err(|e| format!("{e:?}"))?
        .runtime_manifest_hash
        .to_string()
        .strip_prefix("blake3:")
        .ok_or("formal output governing manifest encoding")?
        .to_owned();
    let mut canonical = CanonicalRecordV1 {
        schema_version: match (
            manifest.native_environment_ref.is_some(),
            transition_digest.is_some(),
        ) {
            (true, false) => 5,
            (true, true) => 6,
            (false, false) => 3,
            (false, true) => 4,
        },
        durable_set_transition_digest: transition_digest,
        kind: FormalRecordKindV1::Execution,
        world: body.world.clone(),
        position: body.next_position,
        parent_record_id: body.parent.record_id.clone(),
        original_authority_id: body.authority_id.clone(),
        original_epoch: body.epoch,
        activation_ref: body.activation_ref.clone(),
        request_digest: body.request_digest.clone(),
        payload_digest: body.payload_digest.clone(),
        frozen_reservation_id: Some(body.reservation_id().map_err(|e| e.to_string())?),
        runtime_manifest_digest: body.runtime_manifest_digest.clone(),
        governing_manifest_digest: governing,
        execution_policy_digest: body.execution_policy_digest.clone(),
        before_state_root: body.pre_state_root.clone(),
        after_state_root: state_root,
        action_root: manifest.continuation.context.action_root.clone(),
        event_root: match retained_outputs {
            Some(outputs) => outputs.event_root.clone(),
            None => blake3_hex(&to_cbor(
                &after_world.journal().events[before_world.journal().events.len()..],
            )?),
        },
        result_root: result,
        projection_root: oasis7_world_service::formal_projection::commitments_for_world(
            after_world,
        )?
        .root()?,
        artifact_roots: roots,
        handoff: body.handoff.clone(),
    };
    if let Some(previous) = &manifest.business_tree {
        use oasis7_distfs::controlled_authority::formal::business_material::{
            FORMAL_BUSINESS_ENVELOPE_DOMAIN_V1, FormalBusinessResultEnvelopeV1,
        };
        use oasis7_world_service::{
            CanonicalIntentResultV1, formal_result::FormalBusinessResultTreeV1,
        };
        let new_results = if let Some(outputs) = retained_outputs {
            outputs.new_results.clone()
        } else {
            after
                .capability_revocation_state
                .world_service_results
                .iter()
                .filter(|(key, value)| {
                    before
                        .capability_revocation_state
                        .world_service_results
                        .get(*key)
                        != Some(*value)
                })
                .map(|(_, value)| {
                    serde_json::from_value::<CanonicalIntentResultV1>(value.clone())
                        .map_err(|e| e.to_string())
                })
                .collect::<Result<Vec<_>, _>>()?
        };
        let update = FormalBusinessResultTreeV1::extend_with_parent_proof(
            after_world,
            &canonical,
            previous,
            manifest
                .parent_qualified
                .as_ref()
                .ok_or("formal original parent proof missing")?,
            &new_results,
            business_reader,
        )?;
        canonical.result_root = update.tree.root()?;
        let mut references = vec![
            material.roots[&ArtifactRole::Snapshot].clone(),
            material.roots[&ArtifactRole::Journal].clone(),
            material.roots[&ArtifactRole::Result].clone(),
        ];
        for node in &update.delta.node_writes {
            if blake3_hex(&node.bytes) != node.digest {
                return Err("formal business node write hash mismatch".into());
            }
        }
        let envelope = FormalBusinessResultEnvelopeV1 {
            schema_version: 1,
            domain: FORMAL_BUSINESS_ENVELOPE_DOMAIN_V1.into(),
            execution_result_cbor: to_cbor(record)?,
            tree_descriptor_cbor: update.tree.encode_cbor()?,
            delta: update.delta,
            retained_history_delta: retained_outputs.and_then(|outputs| outputs.delta.clone()),
        }
        .encode()
        .map_err(|e| e.to_string())?;
        references.sort();
        references.dedup();
        let digest = blake3_hex(&envelope);
        material.objects.push(ArtifactObject {
            content_hash: digest.clone(),
            bytes: envelope,
            references,
        });
        material
            .objects
            .sort_by(|a, b| a.content_hash.cmp(&b.content_hash));
        material.roots.insert(ArtifactRole::Result, digest);
        canonical.artifact_roots = material.roots.clone();
    } else if authority.definition().profile_version == 2 {
        return Err("formal profile 2 result lacks predecessor business tree".into());
    }
    verify_record_material(&canonical, &material).map_err(|e| e.to_string())?;
    Ok((canonical, material))
}

pub(in super::super) fn sign_candidate(
    frozen: &ExecutableFormalFrozenV1,
    authority: &VerifiedAuthorityV1,
    parent: &VerifiedFormalCommitV1,
    writer: &SigningKey,
    recovery: Option<&VerifiedRecovery>,
    canonical: CanonicalRecordV1,
    material: ClosedRecord,
) -> Result<FormalCandidateMaterialV1, String> {
    frozen
        .certificate()
        .matches_record(&canonical)
        .map_err(|e| e.to_string())?;
    let signature = writer
        .sign(&canonical_candidate_signing_bytes(&canonical).map_err(|e| e.to_string())?)
        .to_bytes();
    let candidate = FormalCandidateMaterialV1 {
        candidate: SignedCanonicalCandidateV1 {
            record: canonical,
            writer_signature_hex: hex::encode(signature),
        },
        material,
        frozen: Some(frozen.certificate().clone()),
        frozen_material: Some(frozen.material().clone()),
        branch: if recovery.is_some() {
            FormalCompletionBranchV1::ReplayFrozen
        } else {
            FormalCompletionBranchV1::Normal
        },
    };
    verify_formal_candidate(
        &candidate.candidate,
        candidate.frozen.as_ref(),
        authority,
        Some(parent),
        recovery,
        candidate.branch,
    )
    .map_err(|error| error.to_string())?;
    Ok(candidate)
}
