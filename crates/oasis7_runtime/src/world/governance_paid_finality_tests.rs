use super::*;
use crate::world::effect_event_stage::StageError;
use oasis7_formal_protocol::incremental_value::ValueIoBudget;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::CanonicalCborWorkV1;
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};

fn fixture() -> World {
    crate::tests::capability_command_raw_publication_transaction_regressions::captured_command().0
}
fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 100_000_000,
        bytes_remaining: 1 << 34,
        max_depth: 64,
        max_map_keys: 4096,
        max_key_bytes: 65536,
    }
}
fn io() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 0,
        read_bytes_remaining: 0,
        write_bytes_remaining: 0,
    }
}
fn inputs(
    world: &World,
) -> (
    &crate::CapabilityAuthorityRecord,
    &crate::CapabilityAuthorityFinalityProof,
) {
    let (id, record) = world
        .capability_revocation_state
        .authority_records
        .iter()
        .next()
        .unwrap();
    (
        record,
        world
            .capability_revocation_state
            .authority_finality_proofs
            .get(id)
            .unwrap(),
    )
}
#[test]
fn paid_finality_preserves_real_hot_proof_and_releases_all_temporaries() {
    let world = fixture();
    let (record, proof) = inputs(&world);
    world
        .verify_capability_authority_finality_proof(record, proof)
        .unwrap();
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    let mut io = io();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
    let baseline = memory.used();
    world
        .verify_indexed_capability_authority_finality_proof(record, proof, &mut ctx)
        .unwrap();
    assert!(!ctx.is_poisoned());
    assert_eq!(memory.used(), baseline);
    drop(ctx);
    assert_eq!(memory.used(), 0);
    assert_eq!(io.nodes_remaining, 0);
    assert_eq!(io.read_bytes_remaining, 0);
    assert_eq!(io.write_bytes_remaining, 0);
}
#[test]
fn paid_finality_work_and_cancel_fail_closed_without_an_io_allowance() {
    let world = fixture();
    let (record, proof) = inputs(&world);
    for cancelled in [false, true] {
        let memory = MemoryBudget::new(64 << 20, 0).unwrap();
        let mut io = io();
        let mut quota = work();
        if !cancelled {
            quota.visits_remaining = 0;
        }
        let mut ctx = ControlPageContext::new(&memory, &mut io, quota, 1000, || cancelled).unwrap();
        let error = world
            .verify_indexed_capability_authority_finality_proof(record, proof, &mut ctx)
            .unwrap_err();
        if cancelled {
            assert!(matches!(
                error,
                StageError::Control(ControlPageError::Value(
                    oasis7_formal_protocol::incremental_value::ValueTreeError::Cancelled
                ))
            ));
        } else {
            assert!(matches!(error, StageError::Control(_)), "{error:?}");
        }
        assert!(ctx.is_poisoned());
        drop(error);
        drop(ctx);
        assert_eq!(memory.used(), 0);
        assert_eq!(io.nodes_remaining, 0);
    }
}
#[test]
fn paid_finality_error_owns_its_text_after_the_context_has_gone() {
    let world = fixture();
    let (record, original) = inputs(&world);
    let mut proof = original.clone();
    proof.binding.issuer_id.push_str("-wrong");
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    let mut io = io();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
    let error = world
        .verify_indexed_capability_authority_finality_proof(record, &proof, &mut ctx)
        .unwrap_err();
    assert!(ctx.is_poisoned());
    drop(ctx);
    match &error {
        StageError::PaidWorld {
            error: WorldError::CapabilityAuthorizationDenied { reason },
            _fee,
        } => {
            assert_eq!(
                reason,
                "capability authority finality proof does not match authority record"
            );
            assert_eq!(memory.used(), _fee.bytes());
            assert!(memory.used() >= reason.len());
        }
        other => panic!("expected retained original denial, got {other:?}"),
    }
    drop(error);
    assert_eq!(memory.used(), 0);
}
