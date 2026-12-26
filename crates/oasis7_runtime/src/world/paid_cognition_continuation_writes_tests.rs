#![cfg_attr(not(feature = "test_tier_full"), allow(unused_imports))]

use super::*;
use crate::world::{
    World,
    cognition_expiry::{
        originals::read_typed_originals,
        paid::tests::{policy, row},
    },
    paged_actions::tests::{Pages, limits, pages, parent, quota, work},
};
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionError, ExecutionTransaction, RootSetV1},
    incremental_state::{StateDeltaV1, StateScanBudget},
};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_incremental::{
    incremental_cognition_family::qualify_cognition_current_state_v1,
    incremental_cognition_fields::CognitionEnvelopeRefV1,
    incremental_cognition_genesis::prepare_cognition_controls_genesis_v1,
    incremental_cognition_json::prepare_cognition_json_genesis_v1,
    incremental_cognition_json_overlay::{
        CognitionTickOriginalsRequestV1, read_cognition_tick_originals_v1,
    },
    incremental_field_member::MemberRecordLimitsV1,
    incremental_field_read::WorldFieldReadContextV1,
    incremental_json_records::{JsonChangeWorkV1, JsonReadWorkV1, JsonWriteWorkV1},
    incremental_semantic_key::SemanticKeyBudget,
};
use serde_json::json;

impl StatePageWriter for Pages {}

pub(in crate::world) fn keys() -> SemanticKeyBudget {
    SemanticKeyBudget {
        bytes_remaining: 64 << 20,
    }
}
pub(in crate::world) fn record_limits() -> MemberRecordLimitsV1 {
    MemberRecordLimitsV1 {
        semantic_bytes: 4096,
        payload_bytes: 64 << 10,
        record_bytes: 128 << 10,
    }
}
pub(in crate::world) fn read_work() -> JsonReadWorkV1 {
    JsonReadWorkV1 {
        cells_remaining: 100_000,
        json_nodes_remaining: 20_000,
        max_depth: 16,
        max_payload_bytes: 1 << 20,
    }
}
pub(in crate::world) fn write_work() -> JsonWriteWorkV1 {
    JsonWriteWorkV1 {
        cells_remaining: 100_000,
        json_nodes_remaining: 20_000,
        max_json_depth: 16,
        max_pending_node_bytes: 2 << 20,
    }
}

pub(in crate::world) fn genesis(cognition: &Value, pages: &Pages) -> RootSetV1 {
    let memory = &pages.memory;
    let envelope = CognitionEnvelopeRefV1::new(cognition).unwrap();
    let mut sink = pages.clone();
    let mut io = quota();
    let mut work = keys();
    let mut context = MemberRecordWriteContext {
        sink: &mut sink,
        memory,
        io: &mut io,
        key_work: &mut work,
        limits: record_limits(),
        cancelled: || false,
    };
    let mut records = 128;
    let mut writes = Vec::new();
    let mut collect = |write| {
        writes.push(write);
        Ok(())
    };
    prepare_cognition_controls_genesis_v1(envelope, &mut context, &mut records, &mut collect)
        .unwrap();
    prepare_cognition_json_genesis_v1(
        envelope,
        &mut context,
        &mut records,
        &mut write_work(),
        &mut collect,
    )
    .unwrap();
    let mut roots = RootSetV1::empty("cognition-expiry-fixture".into(), [28; 32]).unwrap();
    for root in &mut roots.state {
        let mut mutations = writes
            .iter()
            .filter(|write| write.namespace == root.namespace)
            .map(|write| write.mutation.clone())
            .collect::<Vec<_>>();
        mutations.sort_by(|left, right| left.key.cmp(&right.key));
        let fee = memory.reserve(16 << 20, MemoryClass::Ordinary).unwrap();
        let delta =
            fee.retain(StateDeltaV1::build(root.clone(), mutations, pages, 2 << 20).unwrap());
        sink.put_state_pages(&delta, memory).unwrap();
        *root = delta.after.clone();
    }
    roots
}

#[cfg(feature = "test_tier_full")]
fn world() -> World {
    let ordinary = row("current-immutable", "wake-current", None);
    let due = row("due-ordinal", "wake-due", Some(1));
    let legacy = row("legacy-survivor", "wake-legacy", None);
    let mut world = World::new()
        .try_with_cognition_scheduler(policy(), 1)
        .unwrap();
    let mut old = serde_json::to_value(&legacy).unwrap();
    let fields = old.as_object_mut().unwrap();
    fields.remove("logical_tick");
    fields.remove("finality_block_hash");
    fields.insert(
        "legacy_unrecognized".into(),
        json!("preserved in the original only"),
    );
    world.cognition["continuations"] = json!([ordinary, due, old]);
    world
}

#[cfg(feature = "test_tier_full")]
#[test]
fn continuation_writer_matches_hot_and_rejects_a_late_unfunded_write() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let pages = pages(&memory);
    let world = world();
    let mut native = world.clone();
    native.expire_cognition_continuations_at_tick(2).unwrap();
    let roots = genesis(&world.cognition, &pages);
    let mut io = quota();
    let mut read_keys = keys();
    let family = qualify_cognition_current_state_v1(
        &roots,
        &mut WorldFieldReadContextV1 {
            root: &roots.state[0],
            state: &pages,
            values: ValueReadContext {
                source: &pages,
                memory: &memory,
                class: MemoryClass::Ordinary,
                io: &mut io,
            },
            key_work: &mut read_keys,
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
    let parent = parent(roots.clone());
    let live = parent.fence().unwrap();
    for cap in [0, 1] {
        let mut tx = ExecutionTransaction::begin(
            parent.clone(),
            [39 + cap as u8; 32],
            &pages,
            &memory,
            oasis7_formal_protocol::incremental_execution::TransactionLimits {
                max_writes: cap,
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
            key_work: &mut read_keys,
            semantic_bytes: 4096,
            record_bytes: 128 << 10,
            take_state_error: || None,
            cancelled: || false,
        };
        let guard = overlay.transaction.guard();
        let request = CognitionTickOriginalsRequestV1 {
            current: &family,
            latest_scheduler: None,
            latest_continuations: None,
            scheduler_heap_bytes: 1 << 20,
            continuations_heap_bytes: 1 << 20,
        };
        let raw = read_cognition_tick_originals_v1(
            request,
            &mut overlay,
            &mut read_work(),
            &guard,
            &live,
        )
        .unwrap();
        let mut work_io = quota();
        let mut paid =
            ControlPageContext::new(&memory, &mut work_io, work(), 8192, || false).unwrap();
        let original = read_typed_originals(&raw, &mut paid).unwrap().unwrap();
        if cap == 0 {
            let mut other_io = quota();
            let mut other_ctx =
                ControlPageContext::new(&memory, &mut other_io, work(), 8192, || false).unwrap();
            let other = read_typed_originals(&raw, &mut other_ctx).unwrap().unwrap();
            let other_expiry = other
                .prepare_expiry(2, 8192, &mut other_ctx)
                .unwrap()
                .unwrap();
            assert!(matches!(
                prepare_continuation_rewrites(&original, &other_expiry, 8 << 20, &mut other_ctx),
                Err(PagedActionError::Invalid(LIMIT))
            ));
            assert!(other_ctx.is_poisoned());
        }
        let expiry = original
            .prepare_expiry(2, 8192, &mut paid)
            .unwrap()
            .unwrap();
        let rewrites =
            prepare_continuation_rewrites(&original, &expiry, 8 << 20, &mut paid).unwrap();
        assert_eq!(
            rewrites
                .rows
                .iter()
                .map(|row| row.ordinal)
                .collect::<Vec<_>>(),
            [1, 2]
        );

        let mut sink = pages.clone();
        let guard = overlay.transaction.guard();
        let result = contribute_continuation_rewrites(
            &rewrites,
            &mut overlay,
            &mut MemberRecordWriteContext {
                sink: &mut sink,
                memory: &memory,
                io: &mut quota(),
                key_work: &mut keys(),
                limits: record_limits(),
                cancelled: || false,
            },
            &mut ContinuationRewriteWork {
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
            },
            &guard,
            &live,
        );
        if cap == 0 {
            assert!(matches!(
                result,
                Err(WorldFieldOverlayErrorV1::Execution(
                    ExecutionError::ResourceLimited("write-set entries")
                ))
            ));
            assert!(matches!(
                overlay
                    .transaction
                    .contribute::<(), ExecutionError>(|_| panic!("partial continuation root")),
                Err(ExecutionError::Aborted)
            ));
            continue;
        }
        let updated = result.unwrap();
        let guard = overlay.transaction.guard();
        let verified = read_cognition_tick_originals_v1(
            CognitionTickOriginalsRequestV1 {
                current: &family,
                latest_scheduler: None,
                latest_continuations: Some(&updated),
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
            &**verified.continuations().unwrap().value(),
            &native.cognition["continuations"]
        );
        assert_eq!(
            &**raw.continuations().unwrap().value(),
            &world.cognition["continuations"]
        );
    }
}
