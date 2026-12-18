//! Dark #8337: concrete paid RuntimeAction root; wire into the complete
//! production owner or retire. No execution permission is established here.
use super::{ConsensusActionPayloadBody, ConsensusActionPayloadEnvelope};
use oasis7_client_api::consensus_action_wire::{
    ConsensusActionPayloadBody as SharedBody,
    trusted_runtime_envelope_seed_v1::read_runtime_envelope_in_frame_v1,
};
use oasis7_proto::{
    budgeted_cbor::{CborSpan, DecodeError, DecodeFrame, DecodeResult, decode_budgeted_cbor_root},
    memory_budget::{MemoryBudget, PaidValue, ReservedValue},
};
use oasis7_wasm_abi::CanonicalCborWorkV1;

fn runtime_root(
    frame: &mut DecodeFrame<'_, '_>,
    span: CborSpan,
) -> DecodeResult<ConsensusActionPayloadEnvelope> {
    // Construct within the complete root's existing reservation, then move
    // the fields; no second root, cloned Action, or detached PaidValue.
    let runtime = read_runtime_envelope_in_frame_v1(frame, span)?;
    let SharedBody::RuntimeAction { action } = runtime.body else {
        return Err(DecodeError::Invalid);
    };
    Ok(ConsensusActionPayloadEnvelope {
        version: runtime.version,
        gameplay_submission_origin: runtime.gameplay_submission_origin,
        auth: runtime.auth,
        body: ConsensusActionPayloadBody::RuntimeAction { action },
    })
}

// Dark #8337. Classify inside the same preflight and typed comparison.
// A selected branch owns its error. No other decoder gets a second attempt.
fn catalog_root(
    frame: &mut DecodeFrame<'_, '_>,
    span: CborSpan,
) -> DecodeResult<ConsensusActionPayloadEnvelope> {
    use oasis7_client_api::action_seed::ActionSeedDecode;
    let [version, origin, auth, body] = frame.fields(
        span,
        ["version", "gameplay_submission_origin", "auth", "body"],
        None,
        0,
    )?;
    let (tag, data, depth) = frame.tag(
        body.ok_or(DecodeError::Invalid)?,
        "adjacent",
        "type",
        "data",
        1,
        None,
    )?;
    frame.comparisons(4, tag.0.len())?;
    let cleanup = match tag.0 {
        "runtime_action" => return runtime_root(frame, span),
        "simulator_action" => {
            if origin.is_some() || auth.is_some() {
                return Err(DecodeError::Invalid);
            }
            super::simulator::check_version(frame, version)?;
            return super::simulator::read_body::<false>(frame, data, depth);
        }
        "world_cleanup_v2" => true,
        "world_service_intent" => false,
        _ => return Err(DecodeError::Invalid),
    };
    let version = u8::read_in_frame(frame, version.ok_or(DecodeError::Invalid)?, 1)?;
    if version != 1 || origin.is_some() || auth.is_some() {
        return Err(DecodeError::Invalid);
    }
    let [request] = frame.fields(data.ok_or(DecodeError::Invalid)?, ["request"], None, depth)?;
    let request = request.ok_or(DecodeError::Invalid)?;
    let body = if cleanup {
        ConsensusActionPayloadBody::WorldCleanupV2 {
            request: ActionSeedDecode::read_in_frame(frame, request, depth + 1)?,
        }
    } else {
        ConsensusActionPayloadBody::WorldServiceIntent {
            request: ActionSeedDecode::read_in_frame(frame, request, depth + 1)?,
        }
    };
    Ok(ConsensusActionPayloadEnvelope {
        version,
        gameplay_submission_origin: None,
        auth: None,
        body,
    })
}

fn decode_original<T: serde::Serialize>(
    raw: &ReservedValue<impl std::borrow::Borrow<Vec<u8>>>,
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum: usize,
    build: fn(&mut DecodeFrame<'_, '_>, CborSpan) -> DecodeResult<T>,
) -> DecodeResult<PaidValue<T>> {
    let bytes = std::borrow::Borrow::<Vec<u8>>::borrow(&**raw);
    if !raw.uses_budget(memory) || raw.reserved_bytes() < bytes.capacity() {
        return Err(DecodeError::Memory);
    }
    decode_budgeted_cbor_root(bytes.as_slice(), memory, work, cancelled, maximum, build)
}

/// Structural result decoding only. The consumer must still validate the
/// lookup key, signed request and receipt against its authoritative source.
pub fn decode_paid_canonical_result_v1(
    raw: &ReservedValue<Vec<u8>>,
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum: usize,
) -> DecodeResult<PaidValue<oasis7_client_api::legacy_world_service::CanonicalIntentResultV1>> {
    use oasis7_client_api::action_seed::ActionSeedDecode;
    decode_original(raw, memory, work, cancelled, maximum, |frame, span| {
        ActionSeedDecode::read_in_frame(frame, span, 0)
    })
}

/// Structural qualification only. Keep the original and typed envelope charged
/// to one pool. This does not authenticate the sender or activate ingress.
pub fn decode_paid_consensus_catalog_v1(
    raw: &ReservedValue<Vec<u8>>,
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum: usize,
) -> DecodeResult<PaidValue<ConsensusActionPayloadEnvelope>> {
    decode_original(raw, memory, work, cancelled, maximum, catalog_root)
}

fn charge_batch(
    length: usize,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
) -> DecodeResult<()> {
    if cancelled() {
        return Err(DecodeError::Cancelled);
    }
    let count = u64::try_from(length).map_err(|_| DecodeError::Work)?;
    work.visits_remaining = work
        .visits_remaining
        .checked_sub(count)
        .ok_or(DecodeError::Work)?;
    Ok(())
}

/// Structural probe for validation-only consumers. The caller keeps the
/// originals. Only one envelope and its nested Runtime intent are live at
/// once. A Simulator record does not short-circuit later validation.
/// This does not validate authority, replicated bootstrap or Host policy.
pub fn probe_paid_consensus_batch_for_simulator_v1(
    inputs: &[ReservedValue<Vec<u8>>],
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum_per_root: usize,
) -> Result<bool, super::RuntimeIntentConversionError> {
    charge_batch(inputs.len(), work, cancelled)
        .map_err(super::RuntimeIntentConversionError::Decode)?;
    probe_envelopes(
        inputs,
        memory,
        work,
        cancelled,
        maximum_per_root,
        |_, _, _, _| Ok(()),
        |_, _| {},
    )
    .map(|routes| routes.simulator)
}

#[derive(Debug)]
pub enum CommittedEnvelopeError {
    Payload(super::RuntimeIntentConversionError),
    Metadata(String),
}

impl From<super::RuntimeIntentConversionError> for CommittedEnvelopeError {
    fn from(error: super::RuntimeIntentConversionError) -> Self {
        Self::Payload(error)
    }
}

/// Candidate for Host package validation after separating replicated bootstrap.
/// Returns Simulator presence only after all committed envelopes pass. Metadata
/// errors remain distinct from cancellation, budget and codec failures.
/// No signature, bootstrap or execution authority is established here.
pub fn probe_paid_committed_envelopes_v1(
    inputs: &[ReservedValue<Vec<u8>>],
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum_per_root: usize,
) -> Result<bool, CommittedEnvelopeError> {
    inspect_paid_committed_routes_v1(inputs, memory, work, cancelled, maximum_per_root)
        .map(|routes| routes.simulator)
}

/// Structural facts only. Neither an execution permit nor a signature check.
/// Bootstrap records must be separated by the caller before decoding.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct CommittedRoutesV1 {
    pub cleanup: usize,
    pub legacy: usize,
    pub runtime: bool,
    pub simulator: bool,
}

/// Classify in the metadata pass. Publish nothing until all nested intents
/// and trailing envelopes have passed the same continuing work budget.
pub fn inspect_paid_committed_routes_v1(
    inputs: &[ReservedValue<Vec<u8>>],
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum_per_root: usize,
) -> Result<CommittedRoutesV1, CommittedEnvelopeError> {
    charge_batch(inputs.len(), work, cancelled)
        .map_err(super::RuntimeIntentConversionError::Decode)?;
    probe_envelopes(
        inputs,
        memory,
        work,
        cancelled,
        maximum_per_root,
        check_metadata,
        |_, _| {},
    )
}

fn check_metadata(
    envelope: &ConsensusActionPayloadEnvelope,
    length: usize,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<(), CommittedEnvelopeError> {
    // Prepay the metadata visit and full original-sized scan before validation.
    charge_metadata(length, work, cancelled)
        .map_err(super::RuntimeIntentConversionError::Decode)?;
    super::validate_committed_envelope_v1(envelope).map_err(CommittedEnvelopeError::Metadata)
}

type Intent = crate::SubmitIntentRequest<crate::WorldServicePayloadV1>;

/// Dark #8337. The converted child exists only for nested Runtime intents.
/// Direct requests borrow the original catalog root without another owner.
pub struct RetainedRecordV1 {
    envelope: PaidValue<ConsensusActionPayloadEnvelope>,
    nested: Option<PaidValue<Intent>>,
}

impl RetainedRecordV1 {
    pub fn envelope(&self) -> &ConsensusActionPayloadEnvelope {
        self.envelope.value()
    }

    pub fn intent(&self) -> Option<&Intent> {
        match &self.envelope().body {
            ConsensusActionPayloadBody::WorldServiceIntent { request } => Some(request),
            _ => self.nested.as_ref().map(PaidValue::value),
        }
    }
}

/// Structural routing only. The caller retains the original bytes and must
/// independently enforce block composition, signatures and execution policy.
pub struct RetainedCatalogV1 {
    routes: CommittedRoutesV1,
    records: ReservedValue<Vec<RetainedRecordV1>>,
}

impl RetainedCatalogV1 {
    pub fn routes(&self) -> &CommittedRoutesV1 {
        &self.routes
    }
    pub fn records(&self) -> &[RetainedRecordV1] {
        self.records.as_slice()
    }
}

/// Dark #8337. Retain the same roots that passed the metadata probe. Publish
/// the ordered batch only after every nested conversion and final checkpoint.
pub fn retain_paid_committed_catalog_v1(
    inputs: &[ReservedValue<Vec<u8>>],
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum_per_root: usize,
) -> Result<RetainedCatalogV1, CommittedEnvelopeError> {
    retain_catalog(inputs, memory, work, cancelled, maximum_per_root)
}

/// Dark #8337. Borrow complete committed payload allocations under the same
/// per-buffer reservation checks as owned input. The caller keeps the action
/// backing and original reservations live throughout the read.
pub fn retain_borrowed_committed_catalog_v1(
    inputs: &[ReservedValue<&Vec<u8>>],
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum_per_root: usize,
) -> Result<RetainedCatalogV1, CommittedEnvelopeError> {
    retain_catalog(inputs, memory, work, cancelled, maximum_per_root)
}

fn retain_catalog(
    inputs: &[ReservedValue<impl std::borrow::Borrow<Vec<u8>>>],
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum_per_root: usize,
) -> Result<RetainedCatalogV1, CommittedEnvelopeError> {
    use super::RuntimeIntentConversionError::Decode;
    charge_batch(inputs.len(), work, cancelled).map_err(Decode)?;
    let (backing, mut records) = batch_storage(inputs.len(), memory).map_err(Decode)?;
    let routes = probe_envelopes(
        inputs,
        memory,
        work,
        cancelled,
        maximum_per_root,
        check_metadata,
        |envelope, nested| records.push(RetainedRecordV1 { envelope, nested }),
    )?;
    if cancelled() {
        return Err(Decode(DecodeError::Cancelled).into());
    }
    Ok(RetainedCatalogV1 {
        routes,
        records: backing.retain(records),
    })
}

fn charge_metadata(
    length: usize,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
) -> DecodeResult<()> {
    if cancelled() {
        return Err(DecodeError::Cancelled);
    }
    let bytes = u64::try_from(length).map_err(|_| DecodeError::Work)?;
    let remaining = work
        .bytes_remaining
        .checked_sub(bytes)
        .ok_or(DecodeError::Work)?;
    let visits = work
        .visits_remaining
        .checked_sub(1)
        .ok_or(DecodeError::Work)?;
    work.bytes_remaining = remaining;
    work.visits_remaining = visits;
    Ok(())
}

fn probe_envelopes<E: From<super::RuntimeIntentConversionError>>(
    inputs: &[ReservedValue<impl std::borrow::Borrow<Vec<u8>>>],
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum_per_root: usize,
    check: impl Fn(
        &ConsensusActionPayloadEnvelope,
        usize,
        &mut CanonicalCborWorkV1,
        &mut dyn FnMut() -> bool,
    ) -> Result<(), E>,
    mut retain: impl FnMut(PaidValue<ConsensusActionPayloadEnvelope>, Option<PaidValue<Intent>>),
) -> Result<CommittedRoutesV1, E> {
    use super::RuntimeIntentConversionError::Decode;

    let mut routes = CommittedRoutesV1::default();
    for raw in inputs {
        let envelope =
            decode_original(raw, memory, work, cancelled, maximum_per_root, catalog_root)
                .map_err(Decode)
                .map_err(E::from)?;
        let bytes = std::borrow::Borrow::<Vec<u8>>::borrow(&**raw);
        check(envelope.value(), bytes.len(), work, cancelled)?;
        let mut nested = None;
        match &envelope.value().body {
            ConsensusActionPayloadBody::SimulatorAction { .. } => routes.simulator = true,
            ConsensusActionPayloadBody::RuntimeAction {
                action: super::runtime::Action::WorldServiceIntent { .. },
            } => {
                nested = Some(super::convert_paid_catalog_runtime_intent_v1(
                    &envelope,
                    memory,
                    work,
                    cancelled,
                    maximum_per_root,
                )?);
                routes.legacy += 1;
            }
            ConsensusActionPayloadBody::WorldServiceIntent { .. } => routes.legacy += 1,
            ConsensusActionPayloadBody::WorldCleanupV2 { .. } => routes.cleanup += 1,
            ConsensusActionPayloadBody::RuntimeAction { .. } => routes.runtime = true,
        }
        retain(envelope, nested);
    }
    Ok(routes)
}

/// Dark #8337: qualify an ordered batch without switching ingress. The caller
/// retains the input storage. The outer reservation covers the entire output
/// vector backing, and each element keeps its own conservative root charge
/// so nested intent conversion can borrow it directly. No execution authority.
pub fn decode_paid_consensus_batch_v1(
    inputs: &[ReservedValue<Vec<u8>>],
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum_per_root: usize,
) -> DecodeResult<ReservedValue<Vec<PaidValue<ConsensusActionPayloadEnvelope>>>> {
    charge_batch(inputs.len(), work, cancelled)?;
    let (backing, mut values) = batch_storage(inputs.len(), memory)?;
    for raw in inputs {
        values.push(decode_paid_consensus_catalog_v1(
            raw,
            memory,
            work,
            cancelled,
            maximum_per_root,
        )?);
    }
    Ok(backing.retain(values))
}

fn batch_storage<T>(
    count: usize,
    memory: &MemoryBudget,
) -> DecodeResult<(oasis7_proto::memory_budget::MemoryReservation, Vec<T>)> {
    use oasis7_proto::memory_budget::MemoryClass;
    let bytes = count
        .checked_mul(std::mem::size_of::<T>())
        .ok_or(DecodeError::Memory)?;
    let backing = memory
        .reserve(bytes, MemoryClass::Ordinary)
        .map_err(DecodeError::Pool)?;
    // Declared after backing so errors drop every completed root before refund.
    let mut values = Vec::new();
    values
        .try_reserve_exact(count)
        .map_err(|_| DecodeError::Memory)?;
    if values.capacity() != count {
        return Err(DecodeError::Memory);
    }
    Ok((backing, values))
}

/// Decode a complete concrete RuntimeAction envelope, retaining the original
/// allocation's same-pool owner throughout the full canonical comparison.
/// Side DTOs are rejected until their complete typed roots are available.
/// The caller owns ingress IO and retains both budgets through consumption.
/// Dark #8337: no legacy fallback or active caller switch.
pub fn decode_paid_runtime_consensus_payload_v1(
    raw: &ReservedValue<Vec<u8>>,
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum: usize,
) -> DecodeResult<PaidValue<ConsensusActionPayloadEnvelope>> {
    decode_original(raw, memory, work, cancelled, maximum, runtime_root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_proto::memory_budget::MemoryClass;

    fn work() -> CanonicalCborWorkV1 {
        CanonicalCborWorkV1 {
            visits_remaining: 1_000_000,
            bytes_remaining: 1 << 20,
            max_depth: 64,
            max_map_keys: 256,
            max_key_bytes: 4096,
        }
    }

    #[test]
    fn foreign_and_underpaid_raw_are_fatal_before_decode() {
        let memory = MemoryBudget::new(1024, 0).unwrap();
        let foreign = MemoryBudget::new(1024, 0).unwrap();
        for (pool, paid) in [(&foreign, 8), (&memory, 1)] {
            let fee = pool.reserve(paid, MemoryClass::Ordinary).unwrap();
            let mut bytes = Vec::new();
            bytes.try_reserve_exact(8).unwrap();
            bytes.push(0xf6);
            let raw = fee.retain(bytes);
            let mut allowance = work();
            let mut polls = 0;
            assert!(matches!(
                decode_paid_consensus_catalog_v1(
                    &raw,
                    &memory,
                    &mut allowance,
                    &mut || {
                        polls += 1;
                        false
                    },
                    1024,
                ),
                Err(DecodeError::Memory)
            ));
            assert!(matches!(
                decode_paid_runtime_consensus_payload_v1(
                    &raw,
                    &memory,
                    &mut allowance,
                    &mut || {
                        polls += 1;
                        false
                    },
                    1024,
                ),
                Err(DecodeError::Memory)
            ));
            assert_eq!(allowance.bytes_remaining, work().bytes_remaining);
            assert_eq!(allowance.visits_remaining, work().visits_remaining);
            assert_eq!(polls, 0);
            drop(raw);
            assert_eq!(pool.used(), 0);
        }
        assert_eq!(memory.used(), 0);
        assert_eq!(foreign.used(), 0);
    }

    #[test]
    fn paid_roots_reject_legacy_wire_forms_without_losing_the_original() {
        use super::super::{
            decode_consensus_action_payload_envelope, encode_paid_canonical_consensus_payload_v1,
            runtime,
        };
        const LIMIT: usize = 16 << 20;
        let memory = MemoryBudget::new(LIMIT, 0).unwrap();
        let action = runtime::Action::RegisterAgent {
            agent_id: "agent".into(),
            pos: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
        };
        let bare = serde_cbor::to_vec(&action).unwrap();
        let envelope = ConsensusActionPayloadEnvelope::from_runtime_action(action);
        let mut allowance = work();
        let canonical = encode_paid_canonical_consensus_payload_v1(
            &envelope,
            &memory,
            &mut allowance,
            &mut || false,
            LIMIT,
        )
        .unwrap();
        assert_eq!(canonical[0], 0xa2);
        let mut indefinite = canonical.as_slice().to_vec();
        indefinite[0] = 0xbf;
        indefinite.push(0xff);
        let mut nonminimal = vec![0xb8, 2];
        nonminimal.extend_from_slice(&canonical[1..]);

        // Construct legacy fixtures outside ingress. Charge their full capacity
        // before presenting the same original to both candidate readers.
        for bytes in [bare, indefinite, nonminimal] {
            let raw = memory
                .reserve(bytes.capacity(), MemoryClass::Ordinary)
                .unwrap()
                .retain(bytes);
            assert_eq!(
                decode_consensus_action_payload_envelope(&raw).unwrap(),
                envelope
            );
            let baseline = memory.used();
            for decode in [
                decode_paid_runtime_consensus_payload_v1,
                decode_paid_consensus_catalog_v1,
            ] {
                let before = allowance.bytes_remaining;
                assert!(matches!(
                    decode(&raw, &memory, &mut allowance, &mut || false, LIMIT),
                    Err(DecodeError::Invalid | DecodeError::Verify)
                ));
                assert!(allowance.bytes_remaining < before);
                assert_eq!(memory.used(), baseline);
            }
        }
        for decode in [
            decode_paid_runtime_consensus_payload_v1,
            decode_paid_consensus_catalog_v1,
        ] {
            let typed = decode(&canonical, &memory, &mut allowance, &mut || false, LIMIT).unwrap();
            assert_eq!(typed.value(), &envelope);
            assert_eq!(
                memory.used(),
                canonical.reserved_bytes() + typed.reserved_bytes()
            );
        }
        drop(canonical);
        assert_eq!(memory.used(), 0);
    }
}
