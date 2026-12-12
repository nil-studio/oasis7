use super::*;
use crate::cognition_scheduler::CognitionScheduler;
use crate::world::{
    cognition_expiry::paid::{
        prepare_continuation_expiry,
        tests::{policy, retain, row, wake},
    },
    paged_actions::tests::{quota, work},
};
use oasis7_formal_protocol::incremental_value::ValueTreeError;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::control_page_cbor::ControlPageError;
use serde_json::json;
use std::cell::Cell;

const MAXIMUM: usize = 4096;

fn fixture() -> World {
    let first = row("first", "wake-first", Some(1));
    let second = row("second", "wake-second", Some(1));
    let mut scheduler = CognitionScheduler::try_new(policy(), 1).unwrap();
    scheduler.try_enqueue(wake(&first)).unwrap();
    assert_eq!(scheduler.select_ready(1).len(), 1);
    let mut world = World::new()
        .try_with_cognition_scheduler(policy(), 1)
        .unwrap();
    world.cognition["scheduler_state"] = scheduler.snapshot_json();
    world.cognition["continuations"] = json!([first, second]);
    world.cognition["runtime_binding"] = json!({"world_id": "signed-world", "branch_id": "signed-branch", "finality_epoch": 3, "finality_status": "pending", "reorg_epoch": 2});
    world
}

#[test]
fn paid_expiry_journal_matches_hot_raw_rows_defaults_links_and_head() {
    for oldest in [8, u64::MAX] {
        let world = {
            let mut world = fixture();
            world.cognition["cognition_journal"]["head_seq"] = json!(2);
            world.cognition["cognition_journal"]["events"] = json!([
                {"journal_seq": oldest, "event_digest": "existing:more-sequence"},
                {"journal_seq": 1, "event_digest": "existing:last-parent", "extra": ["retained", null]}
            ]);
            world
        };
        let mut hot = world.clone();
        hot.expire_cognition_continuations_at_tick(2).unwrap();
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let scheduler = retain(&memory, world.cognition_scheduler().unwrap());
        let rows = retain(&memory, world.cognition_continuations_typed().unwrap());
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 10000, || false).unwrap();
        let expiry =
            prepare_continuation_expiry(Some(&scheduler), &rows, 2, MAXIMUM, &mut ctx).unwrap();
        let journal = prepare_expiry_journal(&world, expiry.as_ref(), &mut ctx)
            .unwrap()
            .unwrap();
        assert_eq!(journal.append_count(), 2);
        assert_eq!(journal.head_seq, oldest.saturating_add(2));
        assert_eq!(
            journal.head_digest.as_str(),
            hot.cognition["cognition_journal"]["head_digest"]
                .as_str()
                .unwrap()
        );
        let first = serde_json::to_value(journal.event(0).unwrap()).unwrap();
        let second = serde_json::to_value(journal.event(1).unwrap()).unwrap();
        assert_eq!(first, hot.cognition["cognition_journal"]["events"][2]);
        assert_eq!(second, hot.cognition["cognition_journal"]["events"][3]);
        assert_eq!(first["world_id"], "signed-world");
        assert_eq!(first["logical_tick"], 0);
        assert_eq!(first["parent_event_digest"], "existing:last-parent");
        assert_eq!(second["parent_event_digest"], first["event_digest"]);
        assert_eq!(first["scheduler_action"], "deactivated");
        assert!(second.get("wake").is_none());
        assert!(journal.event(2).is_none());
        assert_eq!(
            world.cognition["cognition_journal"]["events"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
    }
}

#[test]
fn journal_noop_skips_bad_raw_source_and_configured_expiry_keeps_native_rejection() {
    let mut world = fixture();
    world.cognition["cognition_journal"]["events"] = json!({"bad": "shape"});
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let scheduler = retain(&memory, world.cognition_scheduler().unwrap());
    let rows = retain(&memory, world.cognition_continuations_typed().unwrap());
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 10000, || false).unwrap();
    let expiry =
        prepare_continuation_expiry(Some(&scheduler), &rows, 1, MAXIMUM, &mut ctx).unwrap();
    assert!(
        prepare_expiry_journal(&world, expiry.as_ref(), &mut ctx)
            .unwrap()
            .is_none()
    );
    let expiry =
        prepare_continuation_expiry(Some(&scheduler), &rows, 2, MAXIMUM, &mut ctx).unwrap();
    let result = prepare_expiry_journal(&world, expiry.as_ref(), &mut ctx);
    assert!(matches!(result, Err(PagedActionError::Effects(_))));
    assert!(ctx.is_poisoned());
    let mut hot = world.clone();
    assert!(
        matches!(hot.expire_cognition_continuations_at_tick(2), Err(WorldError::DistributedValidationFailed { reason }) if reason == "cognition validation failed: cognition_events_not_array")
    );
    assert_eq!(hot.cognition, world.cognition);
}

#[test]
fn last_paid_journal_cancellation_releases_every_link_and_leaves_the_source() {
    let world = fixture();
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let scheduler = retain(&memory, world.cognition_scheduler().unwrap());
    let rows = retain(&memory, world.cognition_continuations_typed().unwrap());
    let mut io = quota();
    let expiry = {
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 10000, || false).unwrap();
        prepare_continuation_expiry(Some(&scheduler), &rows, 2, MAXIMUM, &mut ctx).unwrap()
    };
    let checks = Cell::new(0);
    {
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 10000, || {
            checks.set(checks.get() + 1);
            false
        })
        .unwrap();
        let original = memory.used();
        let prepared = prepare_expiry_journal(&world, expiry.as_ref(), &mut ctx).unwrap();
        assert!(memory.used() > original);
        drop(prepared);
        assert_eq!(memory.used(), original);
    }
    let last = checks.replace(0);
    assert!(last > 1);
    let original = world.cognition.clone();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 10000, || {
        checks.set(checks.get() + 1);
        checks.get() == last
    })
    .unwrap();
    let charged = memory.used();
    assert!(matches!(
        prepare_expiry_journal(&world, expiry.as_ref(), &mut ctx),
        Err(PagedActionError::Page(ControlPageError::Value(
            ValueTreeError::Cancelled
        )))
    ));
    assert!(ctx.is_poisoned());
    assert_eq!(memory.used(), charged);
    assert_eq!(world.cognition, original);
}
