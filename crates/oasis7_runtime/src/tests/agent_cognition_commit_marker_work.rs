//! The genuine native writer supplies both commit marker digest preimages.
use super::agent_cognition_runtime_hardening::{envelope, response_artifact_for_envelope};
use crate::{World, cognition_recovery::WorldCommitRecordV1, error::WorldError};
use oasis7_formal_protocol::incremental_value::{ValueIoBudget, ValueTreeError};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{CanonicalCborStreamError, CanonicalCborWorkV1};
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use std::cell::Cell;

const WORK: u64 = 1 << 20;

fn run_paid(
    marker: &WorldCommitRecordV1,
    visits: u64,
    cancelled: impl FnMut() -> bool,
) -> Result<Result<(), &'static str>, ControlPageError> {
    let memory = MemoryBudget::new(4 << 20, 0).unwrap();
    let mut io = ValueIoBudget {
        nodes_remaining: 4096,
        read_bytes_remaining: WORK,
        write_bytes_remaining: WORK,
    };
    let mut ctx = ControlPageContext::new(
        &memory,
        &mut io,
        CanonicalCborWorkV1 {
            visits_remaining: visits,
            bytes_remaining: WORK,
            max_depth: 64,
            max_map_keys: 64,
            max_key_bytes: 8192,
        },
        4096,
        cancelled,
    )
    .unwrap();
    let result = World::check_paid_commit_marker_for_test(marker, &mut ctx);
    assert_eq!(ctx.is_poisoned(), !matches!(&result, Ok(Ok(()))));
    drop(ctx);
    assert_eq!(memory.used(), 0);
    result
}

fn assert_native_reason(marker: &WorldCommitRecordV1, reason: &'static str) {
    assert!(matches!(
        World::check_native_commit_marker_for_test(marker),
        Err(WorldError::DistributedValidationFailed { reason: actual }) if actual == reason
    ));
    assert_eq!(run_paid(marker, WORK, || false).unwrap(), Err(reason));
}

#[test]
fn paid_commit_marker_matches_native_preimages_and_first_refusal() {
    let mut without_response = World::new();
    let no_artifact = envelope(&without_response);
    let old_receipt = without_response
        .prepare_cognition_envelope(no_artifact, None)
        .unwrap();
    assert!(old_receipt.response_artifact_digest.is_empty());
    assert!(World::check_native_commit_marker_for_test(&old_receipt).is_ok());
    assert!(run_paid(&old_receipt, WORK, || false).unwrap().is_ok());

    let mut world = World::new();
    let decision = envelope(&world);
    let response = response_artifact_for_envelope(&decision);
    let prepared = world
        .prepare_cognition_envelope(decision, Some(response))
        .unwrap();
    let committed = world
        .finalize_cognition_commit(&prepared.commit_id)
        .unwrap();
    assert_eq!(committed.status, "committed");
    assert!(!committed.response_artifact_digest.is_empty());
    assert!(World::check_native_commit_marker_for_test(&committed).is_ok());
    let polls = Cell::new(0u64);
    assert!(
        run_paid(&committed, WORK, || {
            polls.set(polls.get() + 1);
            false
        })
        .unwrap()
        .is_ok()
    );

    let mut invalid = committed.clone();
    invalid.world_id = "\u{2003}".into();
    invalid.finality_status = "unrecognized".into();
    invalid.agent_turn_id.clear();
    invalid.receipt_digest = "blake3:wrong".into();
    invalid.transport_attempt = 0;
    assert_native_reason(&invalid, "invalid_commit_record");
    invalid.world_id.clone_from(&committed.world_id);
    assert_native_reason(&invalid, "invalid_commit_record_finality");
    invalid
        .finality_status
        .clone_from(&committed.finality_status);
    assert_native_reason(&invalid, "invalid_commit_record_identity");
    invalid.agent_turn_id.clone_from(&committed.agent_turn_id);
    assert_native_reason(&invalid, "invalid_commit_record_digest");
    invalid.receipt_digest.clone_from(&committed.receipt_digest);
    assert_native_reason(&invalid, "invalid_response_artifact_binding");

    let mut legacy = invalid;
    legacy.agent_id.clear();
    legacy.agent_session_id.clear();
    legacy.agent_turn_id.clear();
    legacy.decision_request_id.clear();
    legacy.request_digest.clear();
    legacy.feedback_id.clear();
    assert!(World::check_native_commit_marker_for_test(&legacy).is_ok());
    assert!(run_paid(&legacy, WORK, || false).unwrap().is_ok());

    let (mut short, mut exact) = (0, WORK);
    while exact - short > 1 {
        let visits = short + (exact - short) / 2;
        if matches!(run_paid(&committed, visits, || false), Ok(Ok(()))) {
            exact = visits;
        } else {
            short = visits;
        }
    }
    assert!(run_paid(&committed, exact, || false).unwrap().is_ok());
    assert!(matches!(
        run_paid(&committed, exact - 1, || false),
        Err(ControlPageError::Canonical(
            CanonicalCborStreamError::ResourceLimited(_)
        )) | Err(ControlPageError::Value(ValueTreeError::ResourceLimited(_)))
    ));

    let last_poll = polls.get();
    let seen = Cell::new(0u64);
    assert!(matches!(
        run_paid(&committed, WORK, || {
            seen.set(seen.get() + 1);
            seen.get() >= last_poll
        }),
        Err(ControlPageError::Canonical(
            CanonicalCborStreamError::Cancelled
        )) | Err(ControlPageError::Value(ValueTreeError::Cancelled))
    ));
}

fn cached_paid_committed_receipt_world() -> (World, crate::WorldCommitRecordV1) {
    use std::sync::{Mutex, OnceLock};
    static BASELINE: OnceLock<Mutex<(World, crate::WorldCommitRecordV1)>> = OnceLock::new();
    BASELINE
        .get_or_init(|| {
            let mut world = World::new();
            let decision = envelope(&world);
            let response = response_artifact_for_envelope(&decision);
            let prepared = world
                .prepare_cognition_envelope(decision, Some(response))
                .unwrap();
            let committed = world
                .finalize_cognition_commit(&prepared.commit_id)
                .unwrap();
            Mutex::new((world, committed))
        })
        .lock()
        .expect("lock cached paid committed receipt baseline")
        .clone()
}

#[test]
fn paid_cold_receipt_membership_uses_native_markers_and_exact_signed_pairs() {
    let (world, committed) = cached_paid_committed_receipt_world();
    world.assert_paid_committed_receipt_exact_pair_for_test(&committed);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn paid_cold_receipt_membership_rejects_wrong_digest_registry_entry() {
    let (world, committed) = cached_paid_committed_receipt_world();
    world.assert_paid_committed_receipt_wrong_digest_for_test(&committed);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn paid_cold_receipt_membership_rejects_invalid_unmatched_marker() {
    let (world, committed) = cached_paid_committed_receipt_world();
    world.assert_paid_committed_receipt_unmatched_marker_for_test(&committed);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn paid_cold_receipt_membership_rejects_invalid_receipt_before_marker() {
    let (world, committed) = cached_paid_committed_receipt_world();
    world.assert_paid_committed_receipt_invalid_receipt_before_marker_for_test(&committed);
}
