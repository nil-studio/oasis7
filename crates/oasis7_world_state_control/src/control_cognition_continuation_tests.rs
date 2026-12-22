use super::*;
use oasis7_formal_protocol::incremental_value::ValueIoBudget;
use oasis7_proto::memory_budget::MemoryBudget;
use serde_json::json;
use std::cell::Cell;

const VISITS: u64 = 10_000_000;

fn projection() -> AgentContinuation {
    serde_json::from_value(json!({
        "schema_version": "agent-continuation.v1",
        "continuation_id": "job-continuation",
        "wake_id": "wake-active",
        "world_id": "unbound",
        "branch_id": "main",
        "finality_epoch": 0,
        "finality_status": "pending",
        "reorg_epoch": 0,
        "runtime_manifest_hash": "manifest",
        "agent_id": "agent",
        "agent_session_id": "session",
        "agent_turn_id": "turn",
        "decision_request_id": "request",
        "origin_turn_id": "turn",
        "origin_request_digest": "digest:origin",
        "continuation_proposal_id": "proposal",
        "proposal_digest": "digest:proposal",
        "wake_conditions": [
            {"schema_version": "wake-condition.v1", "kind": "at_or_after_tick", "logical_tick": 9}
        ],
        "remaining_budget": {"unit": "steps", "value": 1},
        "precondition_digest": "digest:precondition",
        "wake_seq": 1,
        "status": "scheduled"
    }))
    .unwrap()
}

fn io() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 0,
        read_bytes_remaining: 0,
        write_bytes_remaining: 0,
    }
}

fn work(visits: u64) -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: visits,
        bytes_remaining: 1 << 24,
        max_depth: 32,
        max_map_keys: 128,
        max_key_bytes: 4096,
    }
}

#[test]
fn paid_continuation_recovers_native_digest_and_keeps_validation_order() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = io();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(VISITS), 1, || false).unwrap();
    let initial = memory.used();
    let mut row = projection();
    let expected = row.status_digest();
    let hydrated = ctx
        .validate_tick_cognition_continuation(&row)
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(hydrated.as_str(), expected.as_str());
    assert!(hydrated.uses_budget(&memory));
    assert!(row.continuation_status_digest.is_none());
    drop(hydrated);
    assert_eq!(memory.used(), initial);

    row.refresh_status_digest();
    row.validate_authoritative().unwrap();
    assert!(
        ctx.validate_tick_cognition_continuation(&row)
            .unwrap()
            .unwrap()
            .is_none()
    );
    row.continuation_status_digest = Some("invalid-digest".into());
    for corrupt_wake in [false, true] {
        if corrupt_wake {
            row.wake_conditions[0].kind = "unknown-kind".into();
        }
        let original = row.validate_authoritative().unwrap_err();
        let paid = ctx
            .validate_tick_cognition_continuation(&row)
            .unwrap()
            .unwrap_err();
        assert_eq!(paid.code(), original.code());
        assert!(!ctx.is_poisoned());
        assert_eq!(memory.used(), initial);
    }
}

#[test]
fn paid_continuation_canonical_callbacks_hold_one_meter_and_first_cause() {
    let legacy = projection();
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(VISITS), 1, || false).unwrap();
    let initial = memory.used();
    let normalized = ctx
        .validate_tick_cognition_continuation(&legacy)
        .unwrap()
        .unwrap();
    let consumed = VISITS - ctx.work.as_ref().unwrap().visits_remaining;
    drop(normalized);
    assert_eq!(memory.used(), initial);
    drop(ctx);

    let mut short_io = io();
    let mut short =
        ControlPageContext::new(&memory, &mut short_io, work(consumed - 1), 1, || false).unwrap();
    let initial = memory.used();
    assert!(matches!(
        short.validate_tick_cognition_continuation(&legacy),
        Err(ControlPageError::Value(ValueTreeError::ResourceLimited(_)))
    ));
    assert!(short.is_poisoned());
    assert_eq!(memory.used(), initial);
    drop(short);

    let mut cancelled_io = io();
    let polls = Cell::new(0);
    let mut cancelled =
        ControlPageContext::new(&memory, &mut cancelled_io, work(VISITS), 1, || {
            polls.set(polls.get() + 1);
            polls.get() > 70
        })
        .unwrap();
    let initial = memory.used();
    assert!(matches!(
        cancelled.validate_tick_cognition_continuation(&legacy),
        Err(ControlPageError::Value(ValueTreeError::Cancelled))
    ));
    assert!(polls.get() > 70 && cancelled.is_poisoned());
    assert_eq!(memory.used(), initial);
}
