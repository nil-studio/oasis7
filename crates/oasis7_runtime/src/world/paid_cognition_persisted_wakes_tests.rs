use super::*;
use crate::{
    cognition_scheduler::CognitionScheduler,
    world::{
        World,
        cognition_expiry::{
            continuation_writes::tests::{genesis, keys, read_work, record_limits, write_work},
            originals::read_typed_originals,
            paid::tests::{policy, row, wake},
        },
        paged_actions::tests::{Pages, limits, pages, quota, work},
    },
};
use oasis7_formal_protocol::{
    controlled_authority::formal::bounded_context::FormalBoundedWorkV1,
    incremental_execution::{ExecutionFactKindV1, ExecutionFactRefV1, ExecutionParent, RootSetV1},
    incremental_state::{StateNamespaceV1, StateScanBudget},
    incremental_value::{ValueReadContext, ValueTreeError},
};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_incremental::{
    incremental_cognition_family::{
        CognitionCurrentStateQualificationV1, qualify_cognition_current_state_v1,
    },
    incremental_cognition_fields::CognitionEnvelopeRefV1,
    incremental_cognition_json_overlay::{
        CognitionTickOriginalsRequestV1, read_cognition_tick_originals_v1,
    },
    incremental_cognition_proof_binding::test_support::{
        signed_binding_for_state, signed_whole_proof_ledger_for_state,
    },
    incremental_field_member::MemberRecordWriteContext,
    incremental_field_overlay::WorldFieldOverlayContextV1,
    incremental_field_read::WorldFieldReadContextV1,
};
use oasis7_world_state::control_page_cbor::ControlPageError;
use serde_json::json;
use std::cell::Cell;

#[cfg_attr(not(feature = "test_tier_full"), allow(dead_code))]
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
    WrongSignedParent,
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
    set_binding(&mut world, case);
    world
}

fn set_binding(world: &mut World, case: Case) {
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
}

#[test]
fn native_persisted_authority_uses_latest_paid_sources_and_old_diagnostics() {
    // The ProofLedger binding is outside these Current graphs. Keep one
    // faithfully built and qualified graph per distinct pair of raw fields.
    run_graph(
        &[Case::Valid, Case::ExplicitNull],
        Some(Case::ExplicitNull),
        false,
    );
}

#[cfg(feature = "test_tier_full")]
#[test]
fn native_persisted_authority_rejects_stale_cancelled_foreign_and_wrong_parent_bindings() {
    run_graph(
        &[
            Case::Stale,
            Case::Cancelled,
            Case::ForeignPool,
            Case::WrongSignedParent,
        ],
        Some(Case::ExplicitNull),
        false,
    );
}

fn with_shared_valid_wake_genesis<R>(
    f: impl FnOnce(&MemoryBudget, &Pages, &World, &RootSetV1) -> R,
) -> R {
    static SHARED: std::sync::OnceLock<std::sync::Mutex<(MemoryBudget, Pages, World, RootSetV1)>> =
        std::sync::OnceLock::new();
    let guard = SHARED
        .get_or_init(|| {
            let graph = world(Case::Valid);
            let memory = MemoryBudget::new(256 << 20, 0).unwrap();
            let shared_pages = pages(&memory);
            let roots = genesis(&graph.cognition, &shared_pages);
            std::sync::Mutex::new((memory, shared_pages, graph, roots))
        })
        .lock()
        .expect("lock shared valid persisted-wake genesis");
    f(&guard.0, &guard.1, &guard.2, &guard.3)
}

#[cfg(feature = "test_tier_full")]
#[test]
fn native_persisted_authority_validates_whole_proof_ledger_bindings() {
    with_shared_valid_wake_genesis(|memory, pages, graph, genesis_roots| {
        let (parent, _) = signed_binding_for_state(
            memory,
            genesis_roots.state.clone(),
            CognitionEnvelopeRefV1::new(&graph.cognition).unwrap(),
        );
        let roots = &parent.roots;
        let family = qualify_cognition_current_state_v1(
            roots,
            &mut WorldFieldReadContextV1 {
                root: &roots.state[0],
                state: pages,
                values: ValueReadContext {
                    source: pages,
                    memory,
                    class: MemoryClass::Ordinary,
                    io: &mut quota(),
                },
                key_work: &mut keys(),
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
        run_whole_proof_ledger_cases(graph, &parent, &family, pages, Case::Valid);
    });
}

#[cfg(feature = "test_tier_full")]
#[test]
fn native_persisted_authority_duplicate_and_malformed_binding_diagnostics() {
    run_graph(
        &[Case::Duplicate, Case::MalformedBinding],
        Some(Case::MalformedBinding),
        false,
    );
}

#[cfg(feature = "test_tier_full")]
#[test]
fn native_persisted_authority_positional_scheduler_original() {
    run_graph(&[Case::Positional], None, false);
}

#[test]
fn native_persisted_authority_in_flight_only_original() {
    run_graph(&[Case::InFlightOnly], None, true);
}

fn run_graph(cases: &[Case], alternate_binding: Option<Case>, include_whole_ledger: bool) {
    if !matches!(
        cases[0],
        Case::Duplicate | Case::MalformedBinding | Case::Positional | Case::InFlightOnly
    ) {
        with_shared_valid_wake_genesis(|memory, pages, valid_graph, roots| {
            let mut graph = valid_graph.clone();
            set_binding(&mut graph, cases[0]);
            run_graph_with_state(
                &graph,
                memory,
                pages,
                roots.state.clone(),
                cases,
                alternate_binding,
                include_whole_ledger,
            );
        });
        return;
    }
    let graph = world(cases[0]);
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let pages = pages(&memory);
    let state = genesis(&graph.cognition, &pages).state;
    run_graph_with_state(
        &graph,
        &memory,
        &pages,
        state,
        cases,
        alternate_binding,
        include_whole_ledger,
    );
}

fn run_graph_with_state(
    graph: &World,
    memory: &MemoryBudget,
    pages: &Pages,
    state: [oasis7_formal_protocol::incremental_state::StateRootV1; 6],
    cases: &[Case],
    alternate_binding: Option<Case>,
    include_whole_ledger: bool,
) {
    let sign = |world: &World, pool: &MemoryBudget| {
        signed_binding_for_state(
            pool,
            state.clone(),
            CognitionEnvelopeRefV1::new(&world.cognition).unwrap(),
        )
    };
    let (parent, binding) = sign(graph, memory);
    let alternate = alternate_binding.map(|case| {
        let mut sibling = graph.clone();
        set_binding(&mut sibling, case);
        let (sibling_parent, sibling_binding) = sign(&sibling, memory);
        assert_eq!(sibling_parent.roots, parent.roots);
        assert_ne!(sibling_parent.commit, parent.commit);
        (sibling, sibling_parent, sibling_binding)
    });
    let foreign_memory = MemoryBudget::new(64 << 20, 0).unwrap();
    let foreign_binding = cases
        .iter()
        .any(|case| matches!(case, Case::ForeignPool))
        .then(|| {
            let (sibling, sibling_parent, _) = alternate.as_ref().unwrap();
            let (foreign_parent, foreign_binding) = sign(sibling, &foreign_memory);
            assert_eq!(&foreign_parent, sibling_parent);
            foreign_binding
        });
    let roots = &parent.roots;
    let family = qualify_cognition_current_state_v1(
        roots,
        &mut WorldFieldReadContextV1 {
            root: &roots.state[0],
            state: pages,
            values: ValueReadContext {
                source: pages,
                memory,
                class: MemoryClass::Ordinary,
                io: &mut quota(),
            },
            key_work: &mut keys(),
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

    for &case in cases {
        let mut base = graph.clone();
        set_binding(&mut base, case);
        let expected = base
            .validate_persisted_cognition_wakes(&base.cognition["scheduler_state"])
            .err();
        let (parent, binding) = match case {
            Case::ExplicitNull | Case::MalformedBinding => {
                let (_, sibling_parent, sibling_binding) = alternate.as_ref().unwrap();
                (sibling_parent, sibling_binding)
            }
            Case::ForeignPool => {
                let (_, sibling_parent, _) = alternate.as_ref().unwrap();
                (sibling_parent, foreign_binding.as_ref().unwrap())
            }
            Case::WrongSignedParent => (&parent, &alternate.as_ref().unwrap().2),
            _ => (&parent, &binding),
        };
        let mut io = quota();
        let mut key_work = keys();
        let live = parent.fence().unwrap();
        let mut tx = ExecutionTransaction::begin(
            parent.clone(),
            [70 + case as u8; 32],
            pages,
            memory,
            limits(),
        )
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
                    source: pages,
                    memory,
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
                ControlPageContext::new(memory, &mut control_io, work(), 4096, || false).unwrap();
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
        let mut ctx = ControlPageContext::new(memory, &mut control_io, work(), 4096, || {
            polls.set(polls.get() + 1);
            matches!(case, Case::Cancelled) && polls.get() > 12
        })
        .unwrap();
        let baseline = memory.used();
        let result = validate_persisted_wakes(&original, binding, &mut tx, &guard, &live, &mut ctx);
        match case {
            Case::Valid => {
                let ready = result.unwrap().unwrap();
                assert!(expected.is_none());
                ready.validate_current(&tx, &live).unwrap();
                assert!(std::ptr::eq(ready.runtime_binding, binding));
                assert!(binding.binding_for_parent(&live, memory).unwrap().is_none());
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
            Case::WrongSignedParent => assert!(matches!(
                result,
                Err(PagedActionError::Page(ControlPageError::Value(
                    ValueTreeError::Invalid("Cognition ProofLedger binding parent/pool")
                )))
            )),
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
    if include_whole_ledger {
        run_whole_proof_ledger_cases(graph, &parent, &family, pages, cases[0]);
    }
}

#[derive(Clone, Copy)]
enum WholeCase {
    Valid,
    NativeRefusal,
    WrongSignedParent,
    Short,
    NoPending,
}

fn run_whole_proof_ledger_cases(
    graph: &World,
    current: &ExecutionParent,
    family: &ReservedValue<CognitionCurrentStateQualificationV1>,
    pages: &Pages,
    graph_case: Case,
) {
    let memory = &pages.memory;
    let mut io = quota();
    let mut key_work = keys();
    let mut reader = WorldFieldReadContextV1 {
        root: current.roots.state_root(StateNamespaceV1::Artifacts),
        state: pages,
        values: ValueReadContext {
            source: pages,
            memory,
            class: MemoryClass::Ordinary,
            io: &mut io,
        },
        key_work: &mut key_work,
        semantic_bytes: 4096,
        record_bytes: 128 << 10,
        take_state_error: || None,
        cancelled: || false,
    };
    let mut sign = |source: &Value| {
        let mut sink = pages.clone();
        signed_whole_proof_ledger_for_state(
            current.roots.state.clone(),
            source,
            &mut MemberRecordWriteContext {
                sink: &mut sink,
                memory,
                io: &mut quota(),
                key_work: &mut keys(),
                limits: record_limits(),
                cancelled: || false,
            },
            &mut write_work(),
            &mut reader,
            &mut read_work(),
        )
    };
    let mut null = graph.clone();
    null.cognition["runtime_binding"] = Value::Null;
    let (null_parent, null_binding) = sign(&null.cognition);
    let valid = matches!(graph_case, Case::Valid).then(|| {
        let mut world = graph.clone();
        let wake = &world.cognition["scheduler_state"]["active"][0];
        world.cognition["runtime_binding"] = json!({
            "world_id": wake["world_id"], "branch_id": wake["branch_id"],
            "finality_epoch": wake["finality_epoch"], "finality_block_hash": wake["finality_block_hash"],
            "finality_status": wake["finality_status"], "reorg_epoch": wake["reorg_epoch"],
            "runtime_manifest_hash": wake["runtime_manifest_hash"],
        });
        assert!(world.validate_persisted_cognition_wakes(&world.cognition["scheduler_state"]).is_ok());
        sign(&world.cognition)
    });
    let cases = if valid.is_some() {
        &[
            WholeCase::Valid,
            WholeCase::NativeRefusal,
            WholeCase::WrongSignedParent,
            WholeCase::Short,
        ][..]
    } else {
        &[WholeCase::NoPending][..]
    };
    for &case in cases {
        let (parent, binding) = match case {
            WholeCase::Valid => {
                let (parent, binding) = valid.as_ref().unwrap();
                (parent, binding)
            }
            WholeCase::NativeRefusal | WholeCase::Short => (&null_parent, &null_binding),
            WholeCase::WrongSignedParent | WholeCase::NoPending => (current, &null_binding),
        };
        let live = parent.fence().unwrap();
        let mut tx = ExecutionTransaction::begin(
            parent.clone(),
            [121 + case as u8; 32],
            pages,
            memory,
            limits(),
        )
        .unwrap();
        let guard = tx.guard();
        let raw = read_cognition_tick_originals_v1(
            CognitionTickOriginalsRequestV1 {
                current: family,
                latest_scheduler: None,
                latest_continuations: None,
                scheduler_heap_bytes: 1 << 20,
                continuations_heap_bytes: 1 << 20,
            },
            &mut WorldFieldOverlayContextV1 {
                transaction: &mut tx,
                values: ValueReadContext {
                    source: pages,
                    memory,
                    class: MemoryClass::Ordinary,
                    io: &mut quota(),
                },
                key_work: &mut keys(),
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
        let mut control =
            ControlPageContext::new(memory, &mut control_io, work(), 4096, || false).unwrap();
        let original = read_typed_originals(&raw, &mut control).unwrap().unwrap();
        let effort = if matches!(case, WholeCase::NoPending) {
            1
        } else {
            1 << 22
        };
        let formal_work = FormalBoundedWorkV1::new(effort, 4 << 20).unwrap();
        let mut stop = || false;
        let mut common = FormalBoundedContextV1::new(memory, &formal_work, &mut stop);
        let mut page_work = read_work();
        if matches!(case, WholeCase::Short) {
            page_work.json_nodes_remaining = 0;
        }
        // The raw originals register reads. Supply the current exact guard;
        // the typed originals themselves retain their earlier read-source cut.
        let guard = tx.guard();
        let field_nodes = reader.values.io.nodes_remaining;
        let result = validate_whole_ledger_persisted_wakes(
            &original,
            CurrentProofLedgerBindingRequestV1 {
                accepted: binding,
                guard: &guard,
                live: &live,
                max_heap_bytes: 64 << 10,
            },
            &mut tx,
            &mut common,
            &mut reader,
            &mut page_work,
            &mut control,
        );
        match case {
            WholeCase::Valid => {
                let validated = result.unwrap().unwrap();
                validated.validate_current(&tx, &live).unwrap();
                assert!(std::ptr::eq(validated.original, &original));
                assert!(validated.runtime_binding.uses_budget(memory));
                tx.append_fact(ExecutionFactRefV1 {
                    kind: ExecutionFactKindV1::Event,
                    id: [122; 32],
                })
                .unwrap();
                assert!(matches!(
                    validated.validate_current(&tx, &live),
                    Err(ExecutionError::StaleGuard)
                ));
            }
            WholeCase::NativeRefusal => {
                let Err(WholeLedgerWakeError::Native(PagedActionError::Effects(paid))) = result
                else {
                    panic!("expected the native wake binding diagnostic");
                };
                let expected = null
                    .validate_persisted_cognition_wakes(&null.cognition["scheduler_state"])
                    .unwrap_err();
                assert_eq!(paid.world_error(), Some(&expected));
            }
            WholeCase::WrongSignedParent => assert!(matches!(
                result,
                Err(WholeLedgerWakeError::Source(
                    CurrentProofLedgerBindingErrorV1::Value(ValueTreeError::Invalid(
                        "Cognition ProofLedger parent/pool"
                    )),
                ))
            )),
            WholeCase::Short => assert!(matches!(
                result,
                Err(WholeLedgerWakeError::Source(
                    CurrentProofLedgerBindingErrorV1::Value(ValueTreeError::ResourceLimited(
                        "effect JSON closure nodes"
                    )),
                ))
            )),
            WholeCase::NoPending => {
                assert!(result.unwrap().is_none());
                assert_eq!(formal_work.remaining_steps(), effort);
                assert_eq!(reader.values.io.nodes_remaining, field_nodes);
                tx.validate_guard(&guard, &live).unwrap();
            }
        }
        if matches!(
            case,
            WholeCase::NativeRefusal | WholeCase::WrongSignedParent | WholeCase::Short
        ) {
            assert!(control.is_poisoned());
            assert!(matches!(
                tx.validate_guard(&guard, &live),
                Err(ExecutionError::Aborted)
            ));
        }
    }
}
