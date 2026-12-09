use super::*;
use crate::world::{
    cognition_expiry::paid::tests::{policy, row, wake},
    paged_actions::tests::{quota, work},
};
use oasis7_formal_protocol::incremental_value::ValueTreeError;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::control_page_cbor::ControlPageError;
use serde_json::json;
use std::cell::Cell;

fn fixture() -> (CognitionScheduler, AgentContinuation) {
    let active = row("shared-origin", "wake-shared-origin", Some(1));
    let mut scheduler = CognitionScheduler::try_new(policy(), 1).unwrap();
    scheduler.try_enqueue(wake(&active)).unwrap();
    (scheduler, active)
}

#[test]
fn native_typed_originals_keep_order_and_first_validated_legacy_origin() {
    let (scheduler, active) = fixture();
    let mut terminal = active.clone();
    terminal.status = crate::cognition_wake::ContinuationStatusV1::Completed;
    terminal.origin_request_digest = "digest:terminal".into();
    terminal.continuation_status_digest = Some("old-invalid-terminal-digest".into());
    let mut first = active.clone();
    first.origin_request_digest = "digest:first".into();
    first.continuation_status_digest = None;
    let mut second = active.clone();
    second.origin_request_digest = "digest:second".into();
    let mut raw = scheduler.snapshot_json();
    let rows = json!([terminal, first, second]);
    let mut hot = World::new();
    hot.cognition["continuations"] = rows.clone();
    for raw_digest in [
        None,
        Some(json!("")),
        Some(json!(false)),
        Some(json!("digest:explicit")),
    ] {
        let active = raw["active"][0].as_object_mut().unwrap();
        if let Some(digest) = &raw_digest {
            active.insert("request_digest".into(), digest.clone());
        } else {
            active.remove("request_digest");
        }
        hot.cognition["scheduler_state"] = raw.clone();
        let expected = hot.cognition_scheduler().unwrap();
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut budget = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut budget, work(), 10_000, || false).unwrap();
        let baseline = memory.used();
        let (typed, originals) = ctx
            .contribute(|ctx| read_configured(&raw, &rows, ctx))
            .unwrap();
        assert_eq!(typed.snapshot_json(), expected.snapshot_json());
        assert_eq!(
            originals.as_slice(),
            hot.cognition_continuations_typed().unwrap()
        );
        assert_eq!(
            typed
                .wake_by_id("wake-shared-origin")
                .unwrap()
                .request_digest,
            if raw_digest.as_ref().and_then(Value::as_str) == Some("digest:explicit") {
                "digest:explicit"
            } else {
                "digest:first"
            }
        );
        assert_eq!(raw["active"][0].get("request_digest"), raw_digest.as_ref());
        let expiries = prepare_continuation_expiry(Some(&typed), &originals, 2, 8192, &mut ctx)
            .unwrap()
            .unwrap();
        assert_eq!((expiries[0].index, expiries[1].index), (1, 2));
        assert!(expiries[0].removed_wake.is_some());
        assert!(expiries[1].removed_wake.is_none());
        drop(expiries);
        drop((typed, originals));
        assert_eq!(memory.used(), baseline);
    }
}

#[test]
fn typed_originals_preserve_native_parse_and_scheduler_refusal_priority() {
    let (scheduler, mut active) = fixture();
    let mut raw = scheduler.snapshot_json();
    raw["backpressure_count"] = json!(99);
    raw["policy"]["max_total_wakes_per_tick"] = json!(0);
    let mut hot = World::new();
    hot.cognition["scheduler_state"] = raw.clone();
    active.continuation_status_digest = Some("wrong-status-digest".into());
    let malformed = json!([active, null]);
    let invalid = json!([active]);
    active.refresh_status_digest();
    let valid = json!([active]);
    for rows in [malformed, invalid, valid] {
        hot.cognition["continuations"] = rows.clone();
        let original = hot.cognition_scheduler().unwrap_err();
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut budget = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut budget, work(), 1, || false).unwrap();
        let result = ctx.contribute(|ctx| read_configured(&raw, &rows, ctx));
        let Err(PagedActionError::Effects(paid)) = result else {
            panic!("native refusal was not maintained");
        };
        assert_eq!(paid.world_error(), Some(&original));
        assert!(ctx.is_poisoned());
    }
}

#[test]
fn typed_originals_release_the_temporary_graph_on_memory_and_cancellation() {
    let (scheduler, active) = fixture();
    let raw = scheduler.snapshot_json();
    let rows = json!([active]);
    let memory = MemoryBudget::new(8 << 10, 0).unwrap();
    let mut budget = quota();
    let mut short = ControlPageContext::new(&memory, &mut budget, work(), 1, || false).unwrap();
    let baseline = memory.used();
    assert!(matches!(
        short.contribute(|ctx| read_configured(&raw, &rows, ctx)),
        Err(PagedActionError::Execution(_))
    ));
    assert_eq!(memory.used(), baseline);
    assert!(short.is_poisoned());

    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut budget = quota();
    let visits = Cell::new(0);
    let mut cancelled = ControlPageContext::new(&memory, &mut budget, work(), 1, || {
        visits.set(visits.get() + 1);
        visits.get() > 100
    })
    .unwrap();
    let baseline = memory.used();
    assert!(matches!(
        cancelled.contribute(|ctx| read_configured(&raw, &rows, ctx)),
        Err(PagedActionError::Page(ControlPageError::Value(
            ValueTreeError::Cancelled
        )))
    ));
    assert_eq!(memory.used(), baseline);
    assert!(cancelled.is_poisoned());
}

#[test]
fn scheduler_prepays_long_prefix_tree_work_even_before_header_refusal() {
    let (scheduler, _) = fixture();
    let mut raw = scheduler.snapshot_json();
    let keys: Vec<_> = (0..128)
        .map(|index| format!("{}-{index:03}", "common-prefix".repeat(7)))
        .collect();
    raw["backpressure_count"] = json!(1);
    raw["backpressure_priority"] =
        Value::Object(keys.iter().map(|key| (key.clone(), json!(1))).collect());
    raw["recovered_wakes"] = json!(keys);

    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let narrowly_paid = || {
        let mut limit = work();
        limit.bytes_remaining = 512 << 10;
        limit
    };
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, narrowly_paid(), 1, || false).unwrap();
    Shape::default().inspect(&raw, 0, &mut ctx).unwrap();
    drop(ctx);

    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, narrowly_paid(), 1, || false).unwrap();
    let before = memory.used();
    assert!(matches!(
        ctx.contribute(|ctx| decode_scheduler(&raw, &[], ctx)),
        Err(PagedActionError::Page(ControlPageError::Value(
            ValueTreeError::ResourceLimited("control consumer bytes")
        )))
    ));
    assert!(ctx.is_poisoned());
    assert_eq!(memory.used(), before);
    drop(ctx);

    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1, || false).unwrap();
    let result = ctx.contribute(|ctx| decode_scheduler(&raw, &[], ctx));
    let Err(PagedActionError::Effects(paid)) = result else {
        panic!("expected the original scheduler header refusal");
    };
    assert_eq!(
        paid.world_error(),
        Some(&WorldError::DistributedValidationFailed {
            reason: "cognition scheduler failed: scheduler_backpressure_mismatch".into(),
        })
    );
}
