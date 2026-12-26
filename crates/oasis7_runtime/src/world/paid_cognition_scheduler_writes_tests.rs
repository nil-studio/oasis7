#![cfg_attr(not(feature = "test_tier_full"), allow(unused_imports))]

use super::{overlay::*, *};
use crate::world::{
    World,
    cognition_expiry::{
        continuation_writes::tests::{genesis, keys, read_work, record_limits, write_work},
        originals::read_typed_originals,
        paid::tests::{policy, row, wake},
    },
    paged_actions::tests::{limits, pages, parent, quota, work},
};
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionError, ExecutionTransaction, TransactionLimits},
    incremental_state::StateScanBudget,
    incremental_value::{ValueReadContext, ValueTreeError},
};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_incremental::{
    incremental_cognition_family::qualify_cognition_current_state_v1,
    incremental_cognition_json_overlay::{
        CognitionJsonPointWorkV1, CognitionTickOriginalsRequestV1, read_cognition_tick_originals_v1,
    },
    incremental_field_member::MemberRecordWriteContext,
    incremental_field_overlay::{WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1},
    incremental_field_read::WorldFieldReadContextV1,
    incremental_json_records::{JsonChangeWorkV1, JsonScalarPathReadWorkV1},
};
use oasis7_world_state::control_page_cbor::ControlPageError;
use serde_json::json;

pub(in crate::world) fn world(positional: bool) -> World {
    let lease = row("lease", "wake-lease", Some(1));
    let first = row("first", "wake-first", Some(1));
    let live = row("live", "wake-live", None);
    let second = row("second", "wake-second", Some(1));
    let blocked = row("blocked", "wake-blocked", Some(1));
    let mut scheduler = CognitionScheduler::try_new(policy(), 4).unwrap();
    for row in [&lease, &first, &live, &second] {
        scheduler.try_enqueue(wake(row)).unwrap();
    }
    assert_eq!(
        scheduler
            .select_ready_if(1, |wake| wake.wake_id == "wake-lease")
            .len(),
        1
    );
    scheduler.try_enqueue(wake(&blocked)).unwrap();
    let mut raw = scheduler.snapshot_json();
    if positional {
        raw = Value::Array(
            [
                "policy",
                "capacity",
                "active",
                "backpressure",
                "backpressure_priority",
                "recovered_wakes",
                "in_flight",
                "logical_tick",
                "cursor",
                "metrics",
            ]
            .into_iter()
            .map(|name| raw[name].clone())
            .collect(),
        );
    } else {
        raw.as_object_mut().unwrap().remove("backpressure_count");
        raw["unrecognized_old_control"] = json!(true);
        let live = raw["active"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|entry| entry["wake_id"] == "wake-live")
            .unwrap();
        live.as_object_mut().unwrap().remove("request_digest");
        live["former_projection"] = json!(null);
    }
    let mut world = World::new()
        .try_with_cognition_scheduler(policy(), 4)
        .unwrap();
    world.cognition["scheduler_state"] = raw;
    // Native expiry order intentionally differs from Scheduler bucket order.
    world.cognition["continuations"] = json!([second, blocked, live, lease, first]);
    world
}

#[cfg(feature = "test_tier_full")]
#[test]
fn scheduler_expiry_publishes_exact_native_mixed_bucket_and_legacy_images() {
    run_scheduler_expiry_cases(false, &[(44, 0), (45, 1)]);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn scheduler_expiry_publishes_positional_legacy_root_replacement_image() {
    run_scheduler_expiry_cases(true, &[(46, 1)]);
}

#[cfg(feature = "test_tier_full")]
fn run_scheduler_expiry_cases(positional: bool, cases: &[(u8, usize)]) {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let pages = pages(&memory);
    let base = world(positional);
    let mut expected = base.clone();
    expected.expire_cognition_continuations_at_tick(2).unwrap();
    let roots = genesis(&base.cognition, &pages);
    let mut base_io = quota();
    let mut base_keys = keys();
    let family = qualify_cognition_current_state_v1(
        &roots,
        &mut WorldFieldReadContextV1 {
            root: &roots.state[0],
            state: &pages,
            values: ValueReadContext {
                source: &pages,
                memory: &memory,
                class: MemoryClass::Ordinary,
                io: &mut base_io,
            },
            key_work: &mut base_keys,
            semantic_bytes: 4096,
            record_bytes: 128 << 10,
            take_state_error: || None,
            cancelled: || false,
        },
        &mut StateScanBudget {
            nodes_remaining: 100_000,
            read_bytes_remaining: 64 << 20,
            leaves_remaining: 1000,
        },
        &mut read_work(),
        &mut 1000,
    )
    .unwrap();
    for &(case, capacity) in cases {
        let mut io = base_io.clone();
        let mut source_keys = base_keys.clone();
        let parent = parent(roots.clone());
        let live = parent.fence().unwrap();
        let mut tx = ExecutionTransaction::begin(
            parent,
            [case; 32],
            &pages,
            &memory,
            TransactionLimits {
                max_writes: capacity,
                ..limits()
            },
        )
        .unwrap();
        let mut overlay = WorldFieldOverlayContextV1 {
            transaction: &mut tx,
            values: ValueReadContext {
                source: &pages,
                memory: &memory,
                class: MemoryClass::Ordinary,
                io: &mut io,
            },
            key_work: &mut source_keys,
            semantic_bytes: 4096,
            record_bytes: 128 << 10,
            take_state_error: || None,
            cancelled: || false,
        };
        let guard = overlay.transaction.guard();
        let raw = read_cognition_tick_originals_v1(
            CognitionTickOriginalsRequestV1 {
                current: &family,
                latest_scheduler: None,
                latest_continuations: None,
                scheduler_heap_bytes: 1 << 20,
                continuations_heap_bytes: 1 << 20,
            },
            &mut overlay,
            &mut read_work(),
            &guard,
            &live,
        )
        .unwrap();
        let mut control_io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut control_io, work(), 8192, || false).unwrap();
        let original = read_typed_originals(&raw, &mut ctx).unwrap().unwrap();
        let expiry = original.prepare_expiry(2, 8192, &mut ctx).unwrap().unwrap();
        assert_eq!(expiry.len(), 4);
        let prepared = prepare_scheduler_expiry(&original, &expiry, 8 << 20, &mut ctx)
            .unwrap()
            .unwrap();
        if positional {
            assert!(matches!(
                prepared.plan.edits.as_slice(),
                [SchedulerEdit::ReplaceRoot]
            ));
        } else {
            assert_eq!(prepared.plan.removed_active.len(), 2);
        }
        assert_eq!(
            &*prepared.plan.after,
            &expected.cognition["scheduler_state"]
        );
        let mut write = MemberRecordWriteContext {
            sink: &mut pages.clone(),
            memory: &memory,
            io: &mut quota(),
            key_work: &mut keys(),
            limits: record_limits(),
            cancelled: || false,
        };
        let mut write_work = SchedulerExpiryWork {
            original: JsonScalarPathReadWorkV1 {
                cells_remaining: 8192,
                json_nodes_remaining: 256,
                max_depth: 16,
            },
            write: CognitionJsonPointWorkV1 {
                point: write_work(),
                changed: JsonChangeWorkV1 {
                    json: read_work(),
                    paths_remaining: 65_536,
                    max_pending_pairs: 64,
                },
            },
        };
        let guard = overlay.transaction.guard();
        let result = contribute_scheduler_expiry(
            &prepared,
            &mut overlay,
            &mut write,
            &mut write_work,
            &guard,
            &live,
        );
        if capacity == 0 {
            assert!(matches!(
                result,
                Err(WorldFieldOverlayErrorV1::Execution(
                    ExecutionError::ResourceLimited("write-set entries")
                ))
            ));
            assert!(matches!(
                overlay
                    .transaction
                    .contribute::<(), ExecutionError>(|_| panic!("partial scheduler root")),
                Err(ExecutionError::Aborted)
            ));
            continue;
        }
        let written = result.unwrap();
        let guard = overlay.transaction.guard();
        let verified = read_cognition_tick_originals_v1(
            CognitionTickOriginalsRequestV1 {
                current: &family,
                latest_scheduler: Some(&written),
                latest_continuations: None,
                scheduler_heap_bytes: 1 << 20,
                continuations_heap_bytes: 1 << 20,
            },
            &mut overlay,
            &mut read_work(),
            &guard,
            &live,
        )
        .unwrap();
        assert_eq!(
            &**verified.scheduler().value(),
            &expected.cognition["scheduler_state"]
        );
        assert_eq!(verified.scheduler().value()["backpressure_count"], 0);
        assert_eq!(
            verified.scheduler().value()["active"][0]["wake_id"],
            "wake-live"
        );
        for bucket in ["in_flight", "backpressure", "backpressure_priority"] {
            assert_eq!(verified.scheduler().value()[bucket], json!({}));
        }
        assert_eq!(
            &**raw.scheduler().value(),
            &base.cognition["scheduler_state"]
        );
        let guard = overlay.transaction.guard();
        assert!(matches!(
            contribute_scheduler_expiry(
                &prepared,
                &mut overlay,
                &mut write,
                &mut write_work,
                &guard,
                &live,
            ),
            Err(WorldFieldOverlayErrorV1::Value(ValueTreeError::Invalid(
                "tick scheduler expiry plan used"
            )))
        ));
    }
}

#[test]
fn deferred_scheduler_member_probes_charge_even_when_the_child_is_absent() {
    let key = "long-common-wake-prefix".repeat(12);
    let before = json!({"backpressure": Value::Object(Map::from_iter([(key, json!(1))]))});
    let after = json!({"backpressure": {}, "backpressure_count": 0});
    let before = before.as_object().unwrap();
    let after = after.as_object().unwrap();
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 8192, || false).unwrap();
    let mut edits = Vec::new();
    prepare_object_edits(before, after, &[], &mut edits, &mut ctx).unwrap();
    assert!(matches!(
        edits.as_slice(),
        [
            SchedulerEdit::Member {
                bucket: Some("backpressure"),
                present: true,
                ..
            },
            SchedulerEdit::Member {
                bucket: None,
                name: "backpressure_count",
                present: false
            }
        ]
    ));
    pay_deferred_probes(before, after, &edits, false, &mut ctx).unwrap();
    drop(ctx);

    let mut budget = work();
    budget.bytes_remaining = 2048;
    let mut ctx = ControlPageContext::new(&memory, &mut io, budget, 8192, || false).unwrap();
    assert!(matches!(
        ctx.contribute(|ctx| pay_deferred_probes(before, after, &edits, false, ctx)),
        Err(PagedActionError::Page(ControlPageError::Value(
            ValueTreeError::ResourceLimited("control consumer bytes")
        )))
    ));
    assert!(ctx.is_poisoned());
}
