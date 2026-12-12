use super::*;
use crate::cognition_scheduler::SchedulerPolicyV1;
use crate::cognition_wake::ContinuationTransition;
use crate::world::{
    World,
    paged_actions::tests::{quota, work},
};
use oasis7_formal_protocol::incremental_value::ValueTreeError;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::control_page_cbor::ControlPageError;
use serde_json::json;
use std::cell::Cell;

const MEMORY: usize = 1 << 20;
const MAXIMUM: usize = 4096;

pub(in crate::world) fn policy() -> SchedulerPolicyV1 {
    SchedulerPolicyV1 {
        schema_version: SchedulerPolicyV1::SCHEMA_VERSION.into(),
        max_total_wakes_per_tick: 1,
        max_wakes_per_agent_per_tick: 1,
        aging_after_ticks: 2,
        max_starvation_ticks: 8,
        initial_priority: 0,
        comparator: SchedulerPolicyV1::COMPARATOR.into(),
        service_order: SchedulerPolicyV1::SERVICE_ORDER.into(),
    }
}

pub(in crate::world) fn row(id: &str, wake: &str, until: Option<u64>) -> AgentContinuation {
    let mut row: AgentContinuation = serde_json::from_value(json!({
        "schema_version": "agent-continuation.v1",
        "continuation_id": id,
        "wake_id": wake,
        "world_id": "unbound",
        "branch_id": "main",
        "finality_epoch": 0,
        "finality_status": "pending",
        "reorg_epoch": 0,
        "runtime_manifest_hash": "manifest-test",
        "agent_id": "agent-expiry",
        "agent_session_id": "session-expiry",
        "agent_turn_id": "turn-expiry",
        "decision_request_id": "request-expiry",
        "origin_turn_id": "turn-expiry",
        "origin_request_digest": "digest:expiry",
        "continuation_proposal_id": "proposal-expiry",
        "proposal_digest": "digest:proposal",
        "wake_conditions": [{"schema_version": "wake-condition.v1", "kind": "at_or_after_tick", "logical_tick": 1}],
        "next_wake_tick": 1,
        "remaining_budget": {"unit": "steps", "value": 2},
        "valid_until_tick": until,
        "precondition_digest": "digest:precondition",
        "wake_seq": 1,
        "status": "scheduled"
    })).unwrap();
    row.refresh_status_digest();
    row.validate_authoritative().unwrap();
    row
}

pub(in crate::world) fn wake(row: &AgentContinuation) -> SchedulerWakeV1 {
    SchedulerWakeV1 {
        schema_version: SchedulerWakeV1::SCHEMA_VERSION.into(),
        wake_id: row.wake_id.clone(),
        continuation_id: row.continuation_id.clone(),
        world_id: row.world_id.clone(),
        branch_id: row.branch_id.clone(),
        finality_epoch: row.finality_epoch,
        finality_block_hash: row.finality_block_hash.clone(),
        finality_status: row.finality_status.clone(),
        reorg_epoch: row.reorg_epoch,
        runtime_manifest_hash: row.runtime_manifest_hash.clone(),
        agent_id: row.agent_id.clone(),
        agent_session_id: row.agent_session_id.clone(),
        agent_turn_id: row.agent_turn_id.clone(),
        decision_request_id: row.decision_request_id.clone(),
        request_digest: row.origin_request_digest.clone(),
        next_wake_tick: 1,
        eligible_since_tick: 0,
        starvation_deadline_tick: 8,
        initial_priority: 0,
        wake_seq: row.wake_seq,
        retry_seq: 0,
        status: "pending".into(),
        pending_reason: "capacity_available".into(),
    }
}

pub(in crate::world) fn retain<T>(memory: &MemoryBudget, value: T) -> ReservedValue<T> {
    memory
        .reserve(8192, MemoryClass::Ordinary)
        .unwrap()
        .retain(value)
}

#[test]
fn paid_expiry_releases_a_lease_even_when_native_has_no_ready_or_backpressure_work() {
    let memory = MemoryBudget::new(MEMORY, 0).unwrap();
    let row = row("first", "wake-first", Some(1));
    let mut scheduler = CognitionScheduler::try_new(policy(), 1).unwrap();
    scheduler.try_enqueue(wake(&row)).unwrap();
    let lease = scheduler.select_ready(1).pop().unwrap();
    let mut hot = World::new()
        .try_with_cognition_scheduler(policy(), 1)
        .unwrap();
    hot.cognition["scheduler_state"] = scheduler.snapshot_json();
    hot.cognition["continuations"] = json!([row]);
    assert_eq!(hot.cognition["scheduler_state"]["active"], json!([]));
    assert_eq!(hot.cognition["scheduler_state"]["backpressure_count"], 0);
    let scheduler = retain(&memory, hot.cognition_scheduler().unwrap());
    let rows = retain(&memory, hot.cognition_continuations_typed().unwrap());
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 10000, || false).unwrap();

    assert!(
        prepare_continuation_expiry(Some(&scheduler), &rows, 1, MAXIMUM, &mut ctx)
            .unwrap()
            .is_none()
    );
    let paid = prepare_continuation_expiry(Some(&scheduler), &rows, 2, MAXIMUM, &mut ctx)
        .unwrap()
        .unwrap();
    assert_eq!(paid.len(), 1);
    let edit = &paid[0];
    assert_eq!(edit.index, 0);
    assert_eq!(edit.original, &rows[0]);
    assert_eq!(edit.logical_tick, 2);
    assert_eq!(edit.status, ContinuationStatusV1::Expired);
    assert_eq!(edit.terminal_disposition, "expired");
    assert_eq!(
        edit.removed_wake,
        Some((ExpiryWakeBucket::InFlight, &lease))
    );
    assert_eq!(scheduler.wake_by_id(&lease.wake_id), Some(lease.clone()));

    assert!(hot.service_cognition_scheduler_tick(2).unwrap().is_empty());
    assert!(hot.cognition_in_flight_wakes().unwrap().is_empty());
    let terminal = &hot.cognition_continuations_typed().unwrap()[0];
    assert_eq!(
        terminal.continuation_status_digest.as_ref(),
        Some(&*edit.status_digest)
    );
    let last = hot.cognition["cognition_journal"]["events"]
        .as_array()
        .unwrap()
        .last()
        .unwrap();
    assert_eq!(last["event_kind"], "ContinuationExpired");
    assert_eq!(last["wake"], json!(lease));
}

#[test]
fn paid_expiry_orders_rows_and_consumes_each_bucket_identity_once() {
    let memory = MemoryBudget::new(MEMORY, 0).unwrap();
    let leased = row("original-lease", "wake-lease", Some(1));
    let queued = row("original-queue", "wake-queue", Some(1));
    let pending = row("original-pending", "wake-pending", Some(1));
    let duplicate = row("second-lease", "wake-lease", Some(1));
    let missing = row("missing", "wake-missing", Some(1));
    let open = row("open", "wake-open", None);
    let boundary = row("boundary", "wake-boundary", Some(2));
    let mut terminal = row("terminal", "wake-terminal", Some(0));
    ContinuationTransition::apply_at_tick(&mut terminal, ContinuationStatusV1::Cancelled, 1)
        .unwrap();
    let mut scheduler = CognitionScheduler::try_new(policy(), 2).unwrap();
    scheduler.try_enqueue(wake(&leased)).unwrap();
    scheduler.select_ready(1);
    scheduler.try_enqueue(wake(&queued)).unwrap();
    scheduler.try_enqueue(wake(&pending)).unwrap();
    let mut hot = CognitionScheduler::from_snapshot_json(scheduler.snapshot_json()).unwrap();
    let scheduler = retain(&memory, scheduler);
    let rows = retain(
        &memory,
        vec![
            pending, terminal, leased, missing, queued, duplicate, open, boundary,
        ],
    );
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 10000, || false).unwrap();
    let paid = prepare_continuation_expiry(Some(&scheduler), &rows, 2, MAXIMUM, &mut ctx)
        .unwrap()
        .unwrap();
    assert_eq!(
        paid.iter().map(|edit| edit.index).collect::<Vec<_>>(),
        [0, 2, 3, 4, 5]
    );
    assert_eq!(
        paid.iter()
            .map(|edit| edit.removed_wake.map(|(bucket, _)| bucket))
            .collect::<Vec<_>>(),
        [
            Some(ExpiryWakeBucket::Backpressure),
            Some(ExpiryWakeBucket::InFlight),
            None,
            Some(ExpiryWakeBucket::Active(0)),
            None,
        ]
    );
    for edit in paid.iter() {
        let mut terminal = edit.original.clone();
        ContinuationTransition::apply_at_tick(&mut terminal, ContinuationStatusV1::Expired, 2)
            .unwrap();
        assert_eq!(
            terminal.continuation_status_digest.as_ref(),
            Some(&*edit.status_digest)
        );
        assert_eq!(
            hot.deactivate_wake(&edit.original.wake_id)
                .unwrap()
                .as_ref(),
            edit.removed_wake.map(|(_, wake)| wake)
        );
    }
    assert!(hot.in_flight_wakes().is_empty());
    assert_eq!(hot.pending_backpressure_count(), 0);
}

#[test]
fn paid_expiry_releases_all_admissions_on_late_failure_and_rejects_foreign_sources() {
    let memory = MemoryBudget::new(MEMORY, 0).unwrap();
    let foreign = MemoryBudget::new(MEMORY, 0).unwrap();
    let rows = retain(
        &memory,
        vec![row("a", "wake-a", Some(1)), row("b", "wake-b", Some(1))],
    );
    let scheduler = retain(&memory, CognitionScheduler::try_new(policy(), 1).unwrap());
    let foreign_rows = retain(&foreign, rows.to_vec());
    let calls = Cell::new(0);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 10000, || {
        calls.set(calls.get() + 1);
        false
    })
    .unwrap();
    let initial = memory.used();
    let batch = prepare_continuation_expiry(Some(&scheduler), &rows, 2, MAXIMUM, &mut ctx)
        .unwrap()
        .unwrap();
    let last = calls.get();
    assert!(last > 1);
    assert!(memory.used() > initial);
    drop(batch);
    assert_eq!(memory.used(), initial);
    assert!(matches!(
        prepare_continuation_expiry(Some(&scheduler), &foreign_rows, 2, MAXIMUM, &mut ctx),
        Err(PagedActionError::Invalid(CAPACITY))
    ));
    assert!(
        prepare_continuation_expiry(None, &foreign_rows, 2, MAXIMUM, &mut ctx)
            .unwrap()
            .is_none()
    );

    let hold = memory
        .reserve(MEMORY - initial - 1, MemoryClass::Ordinary)
        .unwrap();
    assert!(matches!(
        prepare_continuation_expiry(Some(&scheduler), &rows, 2, MAXIMUM, &mut ctx),
        Err(PagedActionError::Execution(_))
    ));
    drop(hold);
    assert_eq!(memory.used(), initial);
    drop(ctx);

    calls.set(0);
    let mut late = ControlPageContext::new(&memory, &mut io, work(), 10000, || {
        calls.set(calls.get() + 1);
        calls.get() == last
    })
    .unwrap();
    let initial = memory.used();
    assert!(matches!(
        prepare_continuation_expiry(Some(&scheduler), &rows, 2, MAXIMUM, &mut late),
        Err(PagedActionError::Page(ControlPageError::Value(
            ValueTreeError::Cancelled
        )))
    ));
    assert_eq!(memory.used(), initial);
    assert!(
        rows.iter()
            .all(|row| row.status == ContinuationStatusV1::Scheduled)
    );
}
