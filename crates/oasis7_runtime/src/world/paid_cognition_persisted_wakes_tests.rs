use super::*;
use crate::{
    cognition_scheduler::CognitionScheduler,
    world::{
        World,
        cognition_expiry::{
            continuation_writes::tests::{genesis, keys, read_work},
            originals::read_typed_originals,
            paid::tests::{policy, row, wake},
        },
        paged_actions::tests::{limits, pages, parent, quota, work},
    },
};
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionFactKindV1, ExecutionFactRefV1},
    incremental_state::StateScanBudget,
    incremental_value::{ValueReadContext, ValueTreeError},
};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_incremental::{
    incremental_cognition_family::qualify_cognition_current_state_v1,
    incremental_cognition_json_overlay::{
        CognitionTickOriginalsRequestV1, read_cognition_tick_originals_v1,
    },
    incremental_field_overlay::WorldFieldOverlayContextV1,
    incremental_field_read::WorldFieldReadContextV1,
};
use oasis7_world_state::control_page_cbor::ControlPageError;
use serde_json::json;
use std::cell::Cell;

#[derive(Clone, Copy)]
enum Case {
    Valid,
    Duplicate,
    ExplicitNull,
    MalformedBinding,
    Positional,
    InFlightOnly,
    Stale,
    Cancelled,
    ForeignPool,
}

fn world(case: Case) -> World {
    let lease = row("lease", "leased-wake", None);
    let active = row("active", "active-wake", None);
    let first = row("first", "a-backpressure", None);
    let last = row("last", "z-backpressure", None);
    let mut scheduler = CognitionScheduler::try_new(policy(), 2).unwrap();
    scheduler.try_enqueue(wake(&lease)).unwrap();
    assert_eq!(scheduler.select_ready(1).len(), 1);
    if !matches!(case, Case::InFlightOnly) {
        for row in [&active, &last, &first] {
            scheduler.try_enqueue(wake(row)).unwrap();
        }
    }
    let mut world = World::new()
        .try_with_cognition_scheduler(policy(), 2)
        .unwrap();
    let mut raw = scheduler.snapshot_json();
    if matches!(case, Case::Positional) {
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
            .map(|field| raw[field].clone())
            .collect(),
        );
    }
    world.cognition["scheduler_state"] = raw;
    let mut rows = vec![lease, last, first, active.clone()];
    if matches!(case, Case::Duplicate | Case::MalformedBinding) {
        let mut first_active = active;
        first_active.agent_id = "other-agent".into();
        first_active.refresh_status_digest();
        rows.insert(0, first_active);
    }
    world.cognition["continuations"] = json!(rows);
    let binding = match case {
        Case::ExplicitNull | Case::ForeignPool => Some(Value::Null),
        Case::MalformedBinding => Some(json!({"finality_block_hash": true})),
        _ => None,
    };
    if let Some(binding) = binding {
        world.cognition["runtime_binding"] = binding;
    } else {
        world
            .cognition
            .as_object_mut()
            .unwrap()
            .remove("runtime_binding");
    }
    world
}

#[test]
fn native_persisted_authority_uses_latest_paid_sources_and_old_diagnostics() {
    let cases = [
        Case::Valid,
        Case::Duplicate,
        Case::ExplicitNull,
        Case::MalformedBinding,
        Case::Positional,
        Case::InFlightOnly,
        Case::Stale,
        Case::Cancelled,
        Case::ForeignPool,
    ];
    for (index, case) in cases.into_iter().enumerate() {
        let base = world(case);
        let expected = base
            .validate_persisted_cognition_wakes(&base.cognition["scheduler_state"])
            .err();
        let memory = MemoryBudget::new(128 << 20, 0).unwrap();
        let foreign = MemoryBudget::new(1 << 20, 0).unwrap();
        let binding_pool = if matches!(case, Case::ForeignPool) {
            &foreign
        } else {
            &memory
        };
        let binding = base.cognition.get("runtime_binding").map(|binding| {
            binding_pool
                .reserve(4096, MemoryClass::Ordinary)
                .unwrap()
                .retain(binding.clone())
        });
        let pages = pages(&memory);
        let roots = genesis(&base.cognition, &pages);
        let mut io = quota();
        let mut key_work = keys();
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
                key_work: &mut key_work,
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
        let parent = parent(roots);
        let live = parent.fence().unwrap();
        let mut tx =
            ExecutionTransaction::begin(parent, [70 + index as u8; 32], &pages, &memory, limits())
                .unwrap();
        let guard = tx.guard();
        let raw = read_cognition_tick_originals_v1(
            CognitionTickOriginalsRequestV1 {
                current: &family,
                latest_scheduler: None,
                latest_continuations: None,
                scheduler_heap_bytes: 1 << 20,
                continuations_heap_bytes: 1 << 20,
            },
            &mut WorldFieldOverlayContextV1 {
                transaction: &mut tx,
                values: ValueReadContext {
                    source: &pages,
                    memory: &memory,
                    class: MemoryClass::Ordinary,
                    io: &mut io,
                },
                key_work: &mut key_work,
                semantic_bytes: 4096,
                record_bytes: 128 << 10,
                take_state_error: || None,
                cancelled: || false,
            },
            &mut read_work(),
            &guard,
            &live,
        )
        .unwrap();
        let mut control_io = quota();
        let original = {
            let mut ctx =
                ControlPageContext::new(&memory, &mut control_io, work(), 4096, || false).unwrap();
            read_typed_originals(&raw, &mut ctx).unwrap().unwrap()
        };
        if matches!(case, Case::Stale) {
            tx.append_fact(ExecutionFactRefV1 {
                kind: ExecutionFactKindV1::Event,
                id: [99; 32],
            })
            .unwrap();
        }
        let guard = tx.guard();
        let polls = Cell::new(0);
        let mut ctx = ControlPageContext::new(&memory, &mut control_io, work(), 4096, || {
            polls.set(polls.get() + 1);
            matches!(case, Case::Cancelled) && polls.get() > 12
        })
        .unwrap();
        let baseline = memory.used();
        let result = validate_persisted_wakes(
            &original,
            binding.as_ref(),
            &mut tx,
            &guard,
            &live,
            &mut ctx,
        );
        match case {
            Case::Valid => {
                let ready = result.unwrap().unwrap();
                assert!(expected.is_none());
                ready.validate_current(&tx, &live).unwrap();
                assert!(ready.runtime_binding.is_none());
                let order = ready
                    .original
                    .scheduler()
                    .persisted_wakes()
                    .map(|wake| wake.wake_id.as_str())
                    .collect::<Vec<_>>();
                assert_eq!(
                    order,
                    [
                        "active-wake",
                        "a-backpressure",
                        "z-backpressure",
                        "leased-wake"
                    ]
                );
                tx.append_fact(ExecutionFactRefV1 {
                    kind: ExecutionFactKindV1::Event,
                    id: [100; 32],
                })
                .unwrap();
                assert!(matches!(
                    ready.validate_current(&tx, &live),
                    Err(ExecutionError::StaleGuard)
                ));
            }
            Case::Positional | Case::InFlightOnly => {
                assert!(result.unwrap().is_none());
                assert!(
                    base.clone()
                        .service_cognition_scheduler_tick(1)
                        .unwrap()
                        .is_empty()
                );
                tx.validate_guard(&guard, &live).unwrap();
            }
            Case::Duplicate | Case::ExplicitNull | Case::MalformedBinding => {
                let Err(PagedActionError::Effects(paid)) = result else {
                    panic!("expected the exact native binding error");
                };
                assert_eq!(paid.world_error(), expected.as_ref());
                assert!(ctx.is_poisoned());
            }
            Case::Stale => assert!(matches!(
                result,
                Err(PagedActionError::Execution(ExecutionError::StaleGuard))
            )),
            Case::Cancelled => assert!(matches!(
                result,
                Err(PagedActionError::Page(ControlPageError::Value(
                    ValueTreeError::Cancelled
                )))
            )),
            Case::ForeignPool => assert!(matches!(result, Err(PagedActionError::Invalid(POOL)))),
        }
        if !matches!(case, Case::Valid) {
            assert_eq!(memory.used(), baseline);
        }
        if !matches!(case, Case::Valid | Case::Positional | Case::InFlightOnly) {
            assert!(matches!(
                tx.validate_guard(&guard, &live),
                Err(ExecutionError::Aborted)
            ));
        }
    }
}
