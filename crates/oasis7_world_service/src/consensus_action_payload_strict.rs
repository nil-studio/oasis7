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
    if !raw.uses_budget(memory) || raw.reserved_bytes() < raw.capacity() {
        return Err(DecodeError::Memory);
    }
    decode_budgeted_cbor_root(
        raw.as_slice(),
        memory,
        work,
        cancelled,
        maximum,
        runtime_root,
    )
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
}
