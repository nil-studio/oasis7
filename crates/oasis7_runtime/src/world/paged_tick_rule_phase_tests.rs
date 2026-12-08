//! Component/real empty-route banks, not a full tick or worker-success claim.
use super::*;
use crate::world::capability_authorization_command_stage::ModuleVmFailureView;
use crate::RuleDecisionMergeError;
use crate::world::World;
use crate::world::paged_actions::{
    PagedActionWorld,
    tests::{Pages, bootstrap, limits, pages, parent, quota, work},
};
use oasis7_agent_api::world_action::{GeoPos, ResourceKind};
use oasis7_formal_protocol::incremental_execution::{ExecutionError, ExecutionTransaction};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{ModuleCallFailure, ModuleCallRequest, ModuleOutput, ModuleSandbox};
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use std::{collections::BTreeMap, path::Path, sync::atomic::AtomicBool};

fn decision(
    verdict: RuleVerdict,
    notes: &[&str],
    cost: i64,
    action: Option<Action>,
) -> RuleDecision {
    RuleDecision {
        action_id: 7,
        verdict,
        override_action: action,
        cost: ResourceDelta {
            entries: if cost == 0 {
                BTreeMap::new()
            } else {
                BTreeMap::from([(ResourceKind::Data, cost)])
            },
        },
        notes: notes.iter().map(|text| text.to_string()).collect(),
    }
}
fn action(x: i64) -> Action {
    Action::MoveAgent {
        agent_id: "actor".into(),
        to: GeoPos::new(x, 0, 0),
    }
}
fn original_merge(action_id: u64, source: &[RuleDecision]) -> RuleDecision {
    crate::merge_rule_decisions(action_id, source.iter().cloned()).unwrap_or_else(|error| {
        RuleDecision {
            action_id,
            verdict: RuleVerdict::Deny,
            override_action: None,
            cost: ResourceDelta::default(),
            notes: vec![crate::world::rules::format_rule_merge_error(&error)],
        }
    })
}
#[test]
fn paid_merge_uses_original_policy_note_order_and_all_closed_error_templates() {
    let mut mismatch = decision(RuleVerdict::Allow, &["mismatch"], 0, None);
    mismatch.action_id = 8;
    let cases = vec![
        vec![],
        vec![
            decision(RuleVerdict::Allow, &["one", "two"], 2, None),
            decision(RuleVerdict::Allow, &["three"], -1, None),
        ],
        vec![
            decision(RuleVerdict::Modify, &["modified"], 0, Some(action(1))),
            decision(RuleVerdict::Deny, &["denied"], 0, None),
        ],
        vec![mismatch],
        vec![decision(RuleVerdict::Modify, &[], 0, None)],
        vec![
            decision(RuleVerdict::Modify, &[], 0, Some(action(1))),
            decision(RuleVerdict::Modify, &[], 0, Some(action(2))),
        ],
        vec![
            decision(RuleVerdict::Allow, &[], i64::MAX, None),
            decision(RuleVerdict::Allow, &[], 1, None),
        ],
    ];
    for source in cases {
        let expected = original_merge(7, &source);
        let memory = MemoryBudget::new(16 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let baseline = memory.used();
        let merged = ctx
            .contribute(|ctx| merge(7, source.iter(), 8 << 20, ctx))
            .unwrap();
        assert_eq!(merged.decision(), &expected);
        assert!(memory.used() > baseline);
        drop(source);
        drop(ctx);
        assert_eq!(merged.decision(), &expected);
        drop(merged);
        assert_eq!(memory.used(), 0);
    }
}
#[test]
fn paid_merge_reserves_its_actual_phase_before_original_clone_at_n_minus_one_and_n() {
    let source = [decision(
        RuleVerdict::Modify,
        &["retained-note"],
        5,
        Some(action(9)),
    )];
    let n = {
        let memory = MemoryBudget::new(16 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let baseline = memory.used();
        let merged = ctx
            .contribute(|ctx| merge(7, source.iter(), 8 << 20, ctx))
            .unwrap();
        let n = memory.used() - baseline;
        drop(merged);
        assert_eq!(memory.used(), baseline);
        n
    };
    for available in [0, n - 1, n] {
        const LIMIT: usize = 16 << 20;
        let memory = MemoryBudget::new(LIMIT, 0).unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let filler = memory
            .reserve(LIMIT - memory.used() - available, MemoryClass::Ordinary)
            .unwrap();
        let before = memory.used();
        let result = ctx.contribute(|ctx| merge(7, source.iter(), 8 << 20, ctx));
        if available < n {
            assert!(matches!(
                result,
                Err(PagedActionError::Execution(ExecutionError::Memory(_)))
            ));
            assert!(ctx.is_poisoned());
            assert_eq!(memory.used(), before);
        } else {
            let merged = result.unwrap();
            assert_eq!(merged.decision(), &source[0]);
            assert_eq!(memory.used(), before + n);
            drop(merged);
            assert_eq!(memory.used(), before);
        }
        drop(filler);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}
#[test]
fn original_merge_diagnostic_has_no_fixed_512_byte_admission_or_unfunded_growth() {
    let errors = [
        RuleDecisionMergeError::ActionIdMismatch {
            expected: u64::MAX,
            got: u64::MAX - 1,
        },
        RuleDecisionMergeError::MissingOverride {
            action_id: u64::MAX,
        },
        RuleDecisionMergeError::ConflictingOverride {
            action_id: u64::MAX,
        },
        RuleDecisionMergeError::CostOverflow {
            action_id: u64::MAX,
            kind: ResourceKind::Electricity,
            current: i64::MIN,
            delta: i64::MAX,
        },
    ];
    for error in errors {
        let expected = crate::world::rules::format_rule_merge_error(&error);
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let baseline = memory.used();
        let merged = ctx
            .contribute(|ctx| deny_merge_error(7, &error, 1 << 19, ctx))
            .unwrap();
        assert_eq!(merged.decision().notes, [expected]);
        assert_eq!(
            memory.used() - baseline,
            size_of::<RuleDecision>() + size_of::<String>() + merged.decision().notes[0].len()
        );
        drop(merged);
        assert_eq!(memory.used(), baseline);
    }
}
struct MustNotCall;
impl ModuleSandbox for MustNotCall {
    fn call(
        &mut self,
        _: &ModuleCallRequest,
    ) -> std::result::Result<ModuleOutput, ModuleCallFailure> {
        panic!("empty Rule route called provider")
    }
}
fn owner(world: World, p: &Pages) -> PagedActionWorld<Pages> {
    let owner = bootstrap(world, p);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&p.memory, &mut io, work(), 1_000_000, || false).unwrap();
    owner
        .bootstrap_effects(&mut p.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap()
}
#[test]
fn complete_empty_rule_route_matches_hot_for_move_and_other_action_without_worker() {
    for action in [
        action(9),
        Action::RegisterAgent {
            agent_id: "new".into(),
            pos: GeoPos::new(0, 0, 0),
        },
    ] {
        let mut world = World::new();
        world.module_registry = Default::default();
        world.state.module_instances.clear();
        world.state.installed_module_targets.clear();
        let envelope = ActionEnvelope {
            governance_authorization: None,
            committed_recipe_origin: None,
            id: 7,
            action,
        };
        let expected = world
            .evaluate_rule_decisions(&envelope, &mut MustNotCall)
            .unwrap();
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let p = pages(&memory);
        let owner = owner(world, &p);
        let base = &owner.state().world;
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let mut tx = ExecutionTransaction::begin(
            parent(owner.roots().clone()),
            [8; 32],
            &p,
            &memory,
            limits(),
        )
        .unwrap();
        let mut sink = p.clone();
        let control =
            IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, 8 << 20).unwrap();
        let mut stage = TrustedCommandStage::new_indexed(base, &control).unwrap();
        let read_stock = |id: &str| {
            control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| {
                    ctx.contribute(|ctx| {
                        ctx.charge_work(1, id.len() as u64)?;
                        Ok::<_, PagedActionError>(
                            base.state.agents.get(id).map(|cell| &cell.state.resources),
                        )
                    })
                })
            })
        };
        let sources = RulePhaseSources {
            selection: ModuleSelectionSources {
                registry: &base.module_registry,
                instances: &base.state.module_instances,
                installed_targets: &base.state.installed_module_targets,
            },
            modules: PaidModuleSources {
                registry: &base.module_registry,
                world_manifest: &base.manifest,
                artifacts: &base.module_artifact_bytes,
                artifact_owners: &base.state.module_artifact_owners,
                capabilities: &base.capabilities,
                policies: &base.policies,
                treasury: &base.state.resources,
                read_stock: &read_stock,
            },
        };
        let cancelled = AtomicBool::new(false);
        let mut worker = RawCommandWorker {
            executable: WorkerExecutableV1::FixturePath(Path::new("not-a-worker")),
            limits: WorkerLimitsV1 {
                address_space_bytes: 8 << 20,
                max_request_bytes: 1 << 20,
                max_output_bytes: 2 << 20,
                wall_time_ms: 1000,
            },
            cancelled: &cancelled,
            maximum_owned: 8 << 20,
        };
        let outcome = run_rule_phases(
            &mut stage,
            &control,
            &sources,
            &envelope,
            &mut worker,
            8 << 20,
        )
        .unwrap_or_else(|error| panic_rule_phase_failure("real empty Rule phase failed", error));
        assert_eq!(outcome.decision(), &expected.0);
        assert_eq!(outcome.movement_rejection_cost(), expected.1.as_ref());
        assert!(!control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
        // A successful zero-invocation phase must have actually finished its
        // route, otherwise this next real begin is rejected as nested.
        stage.begin_indexed_module_route(&control).unwrap();
        stage.finish_indexed_module_route(&control).unwrap();
        let parts = stage.into_indexed_parts().unwrap();
        assert!(parts.events.is_empty(), "empty Rule phase emitted an audit");
        drop(parts);
        drop(sources);
        drop(control);
        drop(ctx);
        drop(tx);
        drop(owner);
        drop(sink);
        drop(p);
        assert_eq!(outcome.decision(), &expected.0);
        assert!(memory.used() > 0);
        drop(outcome);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn actual_rule_invocation_builds_paid_input_and_keeps_missing_artifact_failure_before_any_rule_audit()
 {
    use oasis7_wasm_abi::{
        ModuleKind, ModuleLimits, ModuleManifest, ModuleRecord, ModuleRegistry, ModuleRole,
        ModuleSubscription,
    };
    let mut world = World::new();
    world.module_registry = Default::default();
    world.state.module_instances.clear();
    world.state.installed_module_targets.clear();
    let manifest = ModuleManifest {
        module_id: "rule.actual".into(),
        name: "actual phase".into(),
        version: "1".into(),
        kind: ModuleKind::Reducer,
        role: ModuleRole::Domain,
        wasm_hash: "a".repeat(64),
        interface_version: "wasm-1".into(),
        exports: vec!["call".into()],
        subscriptions: vec![ModuleSubscription {
            stage: Some(ModuleSubscriptionStage::PreAction),
            action_kinds: vec!["*".into()],
            event_kinds: vec![],
            filters: None,
        }],
        required_caps: vec![],
        abi_contract: Default::default(),
        artifact_identity: None,
        limits: ModuleLimits::unbounded(),
    };
    world
        .module_registry
        .active
        .insert(manifest.module_id.clone(), manifest.version.clone());
    world.module_registry.records.insert(
        ModuleRegistry::record_key(&manifest.module_id, &manifest.version),
        ModuleRecord {
            manifest,
            registered_at: 0,
            registered_by: "fixture".into(),
            audit_event_id: None,
        },
    );
    let envelope = ActionEnvelope {
        governance_authorization: None,
        committed_recipe_origin: None,
        id: 7,
        action: Action::RegisterAgent {
            agent_id: "new".into(),
            pos: GeoPos::new(0, 0, 0),
        },
    };
    let mut hot = world.clone();
    let before = hot.journal.events.len();
    let error = hot
        .evaluate_rule_decisions(&envelope, &mut MustNotCall)
        .unwrap_err();
    let expected_events = &hot.journal.events[before..];
    assert_eq!(expected_events.len(), 1);
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let owner = owner(world, &p);
    let base = &owner.state().world;
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &p,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = p.clone();
    let control =
        IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, 8 << 20).unwrap();
    let mut stage = TrustedCommandStage::new_indexed(base, &control).unwrap();
    let read_stock = |id: &str| {
        control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.charge_work(1, id.len() as u64)?;
                    Ok::<_, PagedActionError>(
                        base.state.agents.get(id).map(|cell| &cell.state.resources),
                    )
                })
            })
        })
    };
    let sources = RulePhaseSources {
        selection: ModuleSelectionSources {
            registry: &base.module_registry,
            instances: &base.state.module_instances,
            installed_targets: &base.state.installed_module_targets,
        },
        modules: PaidModuleSources {
            registry: &base.module_registry,
            world_manifest: &base.manifest,
            artifacts: &base.module_artifact_bytes,
            artifact_owners: &base.state.module_artifact_owners,
            capabilities: &base.capabilities,
            policies: &base.policies,
            treasury: &base.state.resources,
            read_stock: &read_stock,
        },
    };
    let cancelled = AtomicBool::new(false);
    let mut worker = RawCommandWorker {
        executable: WorkerExecutableV1::FixturePath(Path::new("not-a-worker")),
        limits: WorkerLimitsV1 {
            address_space_bytes: 8 << 20,
            max_request_bytes: 1 << 20,
            max_output_bytes: 2 << 20,
            wall_time_ms: 1000,
        },
        cancelled: &cancelled,
        maximum_owned: 8 << 20,
    };
    let failure = match run_rule_phases(
        &mut stage,
        &control,
        &sources,
        &envelope,
        &mut worker,
        8 << 20,
    ) {
        Err(RulePhaseFailure::Vm(failure)) => failure,
        Err(error) => panic_rule_phase_failure(
            "actual invocation expected missing-artifact VM error",
            error,
        ),
        Ok(_) => panic!("actual invocation unexpectedly succeeded"),
    };
    match error {
        crate::WorldError::ModuleCallFailed {
            module_id,
            trace_id,
            code,
            detail,
        } => {
            let value = failure.failure();
            assert_eq!(value.module_id, module_id);
            assert_eq!(value.trace_id, trace_id);
            assert_eq!(value.code, code);
            assert_eq!(value.detail, detail);
        }
        other => panic!("unexpected Hot error {other:?}"),
    }
    assert!(
        !control.with_io(|_, _, _, ctx| ctx.is_poisoned()),
        "VM DATA is not the fatal driver boundary"
    );
    let parts = stage.into_indexed_parts().unwrap();
    assert_eq!(parts.events, expected_events);
    assert!(
        parts
            .events
            .iter()
            .all(|event| !matches!(event.body, crate::WorldEventBody::RuleDecisionRecorded(_)))
    );
    drop(parts);
    drop(sources);
    drop(control);
    drop(ctx);
    drop(tx);
    drop(owner);
    drop(sink);
    drop(p);
    assert!(!failure.failure().detail.is_empty());
    assert!(memory.used() > 0);
    drop(failure);
    assert_eq!(memory.used(), 0);
}

#[test]
fn captured_holder_write_is_prepaid_even_when_geometric_backing_has_a_free_slot() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut limited = work();
    // Root holder:1; first row:write1+growth1; second:1+2;
    // third:1+3. Keep one additional visit to exhaust explicitly only after
    // the real paid holder exists with spare capacity.
    limited.visits_remaining = 11;
    let mut ctx = ControlPageContext::new(&memory, &mut io, limited, 1_000_000, || false).unwrap();
    let mut rows: Rows<u64> = ctx.contribute(Rows::new).unwrap();
    for value in [1, 2, 3] {
        ctx.contribute(|ctx| rows.reserve_one(1 << 19, ctx))
            .unwrap();
        rows.push(value);
    }
    assert_eq!(rows.values.len(), 3);
    assert_eq!(rows.values.capacity(), 4);
    ctx.charge_work(1, 0).unwrap();
    let before = memory.used();
    let result = ctx.contribute(|ctx| rows.reserve_one(1 << 19, ctx));
    assert!(matches!(
        result,
        Err(PagedActionError::Page(
            oasis7_world_state::control_page_cbor::ControlPageError::Value(
                oasis7_formal_protocol::incremental_value::ValueTreeError::ResourceLimited(
                    "control consumer visits"
                )
            )
        ))
    ));
    assert!(ctx.is_poisoned());
    assert_eq!(rows.values, [1, 2, 3]);
    assert_eq!(memory.used(), before);
    drop(rows);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

fn append_paid_emit<R, W, C>(
    stage: &mut TrustedCommandStage<'_>,
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    emit: &oasis7_wasm_abi::ModuleEmit,
) where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    use oasis7_world_state::control_page_cbor::{
        ModuleEmitEventParts, TickEventMeta, WorldEventBodyParts,
    };
    let event = control
        .with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.construct_tick_event_parts(
                    TickEventMeta {
                        id: stage.next_event_id(),
                        time: stage.state_time_for_route(),
                        caused_by: None,
                    },
                    WorldEventBodyParts::ModuleEmitted(ModuleEmitEventParts {
                        module_id: "rule.height",
                        trace_id: "trace.height",
                        kind: &emit.kind,
                        payload: &emit.payload,
                    }),
                    8 << 20,
                )
                .map_err(PagedActionError::from)
            })
        })
        .unwrap();
    stage
        .append_indexed_module_event(control, event)
        .unwrap_or_else(|_| panic!("paid module emit"));
}
fn hot_emit(emit: &oasis7_wasm_abi::ModuleEmit) -> crate::WorldEventBody {
    crate::WorldEventBody::ModuleEmitted(oasis7_wasm_abi::ModuleEmitEvent {
        module_id: "rule.height".into(),
        trace_id: "trace.height".into(),
        kind: emit.kind.clone(),
        payload: emit.payload.clone(),
    })
}
fn main_input_height<R, W, C>(
    stage: &TrustedCommandStage<'_>,
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    sources: &RulePhaseSources<'_>,
    envelope: &ActionEnvelope,
    manifest: &oasis7_wasm_abi::ModuleManifest,
) -> u64
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    let (_trace, input) = rule_input::prepare_action_rule_input(
        stage,
        control,
        sources.modules.world_manifest,
        rule_input::RuleActionInputRequest {
            module_id: "rule.height",
            instance_id: "rule.height",
            manifest,
            envelope,
            stage: ModuleSubscriptionStage::PreAction,
            result_event: None,
        },
        8 << 20,
    )
    .unwrap();
    let decoded: oasis7_wasm_abi::ModuleCallInput =
        serde_cbor::from_slice(input.as_slice()).unwrap();
    decoded.ctx.journal_height.unwrap()
}
fn policy_inputs_match_original<R, W, C>(
    hot: &mut TrustedCommandStage<'_>,
    paid: &mut TrustedCommandStage<'_>,
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    sources: &RulePhaseSources<'_>,
    manifest: &oasis7_wasm_abi::ModuleManifest,
    expected_height: u64,
) where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    use crate::world::capability_authorization_command_stage::ModuleCallTarget;
    let effect = oasis7_wasm_abi::ModuleEffectIntent {
        kind: "effect.height".into(),
        params: serde_json::json!({"x":1}),
        cap_ref: "cap.height".into(),
        cap_slot: None,
    };
    let original = hot
        .prepare_policy_hook_input_for_call(
            "rule.height",
            "trace.height",
            "policy.height",
            manifest,
            &effect,
            "cap.height",
        )
        .unwrap_or_else(|_| panic!("Hot policy input"));
    let mut target = PaidModuleCallTarget::new(paid, control, sources.modules(), 8 << 20).unwrap();
    let actual = target
        .prepare_policy_hook_input_for_call(
            "rule.height",
            "trace.height",
            "policy.height",
            manifest,
            &effect,
            "cap.height",
        )
        .unwrap_or_else(|_| panic!("paid policy input"));
    assert_eq!(
        actual.input.as_slice(),
        original.input.as_slice(),
        "policy hook changed original CBOR view"
    );
    let decoded: oasis7_wasm_abi::ModuleCallInput =
        serde_cbor::from_slice(actual.input.as_slice()).unwrap();
    assert_eq!(decoded.ctx.journal_height, Some(expected_height));
}
#[test]
fn route_publication_and_rule_audit_trim_between_phases_but_not_inside_a_phase() {
    use crate::{CausedBy, RuleDecisionRecord};
    use oasis7_wasm_abi::{ModuleEmit, ModuleKind, ModuleLimits, ModuleManifest, ModuleRole};
    let mut world = World::new();
    world.state.time = 19;
    world.runtime_memory_limits.max_journal_events = 2;
    for n in [1, 2] {
        world
            .append_event(
                crate::WorldEventBody::ModuleEmitted(oasis7_wasm_abi::ModuleEmitEvent {
                    module_id: "seed".into(),
                    trace_id: "seed".into(),
                    kind: "seed".into(),
                    payload: serde_json::json!(n),
                }),
                None,
            )
            .unwrap();
    }
    assert_eq!(world.journal.events.len(), 2);
    let mut hot = world.clone();
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let owner = owner(world, &p);
    let base = &owner.state().world;
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &p,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = p.clone();
    let control =
        IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, 8 << 20).unwrap();
    let mut stage = TrustedCommandStage::new_indexed(base, &control).unwrap();
    let read_stock = |id: &str| {
        control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.charge_work(1, id.len() as u64)?;
                    Ok::<_, PagedActionError>(
                        base.state.agents.get(id).map(|cell| &cell.state.resources),
                    )
                })
            })
        })
    };
    let sources = RulePhaseSources {
        selection: ModuleSelectionSources {
            registry: &base.module_registry,
            instances: &base.state.module_instances,
            installed_targets: &base.state.installed_module_targets,
        },
        modules: PaidModuleSources {
            registry: &base.module_registry,
            world_manifest: &base.manifest,
            artifacts: &base.module_artifact_bytes,
            artifact_owners: &base.state.module_artifact_owners,
            capabilities: &base.capabilities,
            policies: &base.policies,
            treasury: &base.state.resources,
            read_stock: &read_stock,
        },
    };
    let manifest = ModuleManifest {
        module_id: "policy.height".into(),
        name: "height".into(),
        version: "1".into(),
        kind: ModuleKind::Pure,
        role: ModuleRole::Domain,
        wasm_hash: "a".repeat(64),
        interface_version: "wasm-1".into(),
        exports: vec![],
        subscriptions: vec![],
        required_caps: vec![],
        abi_contract: Default::default(),
        artifact_identity: None,
        limits: ModuleLimits::unbounded(),
    };
    let envelope = ActionEnvelope {
        id: 7,
        action: action(9),
        governance_authorization: None,
        committed_recipe_origin: None,
    };
    let raw = serde_cbor::to_vec(&ModuleOutput {
        new_state: None,
        effects: vec![],
        emits: vec![ModuleEmit {
            kind: "rule.decision".into(),
            payload: serde_json::json!({"action_id":7,"verdict":"allow","notes":["height"]}),
        }],
        tick_lifecycle: None,
        output_bytes: 0,
    })
    .unwrap();
    let output = control
        .with_control(|_, _, _, ctx| ctx.try_decode_module_output_wire(&raw, 8 << 20))
        .unwrap()
        .unwrap();
    let emit = &output.output().emits[0];
    // This component bank starts with real paid-decoded output, not a claimed
    // successful VM call. It exercises the actual input/publication consumers.
    stage.begin_indexed_module_route(&control).unwrap();
    let mut hot_general = TrustedCommandStage::new(&hot).unwrap();
    assert_eq!(
        main_input_height(&stage, &control, &sources, &envelope, &manifest),
        hot_general.journal_height_for_route()
    );
    append_paid_emit(&mut stage, &control, emit);
    hot_general.append_event(hot_emit(emit)).unwrap();
    assert_eq!(stage.journal_height_for_route(), 3);
    assert_eq!(hot_general.journal_height_for_route(), 3);
    assert_eq!(
        main_input_height(&stage, &control, &sources, &envelope, &manifest),
        3
    );
    policy_inputs_match_original(
        &mut hot_general,
        &mut stage,
        &control,
        &sources,
        &manifest,
        3,
    );
    stage.finish_indexed_module_route(&control).unwrap();
    let (_, prepared) = hot_general.prepare_route(Ok(1)).unwrap().unwrap();
    prepared.install(&mut hot).unwrap();
    assert_eq!(hot.journal.events.len(), 2);
    // Actual Rule reader + history audit happens only after route publication.
    let decision = stage
        .consume_indexed_rule_output(
            &control,
            RuleOutputSource {
                module_id: "rule.height",
                trace_id: "trace.height",
                output: &output,
                action_id: 7,
                stage: ModuleSubscriptionStage::PreAction,
            },
            8 << 20,
        )
        .unwrap_or_else(|_| panic!("actual Rule audit"))
        .unwrap();
    let value = decision.decision();
    hot.record_rule_decision(
        RuleDecisionRecord {
            action_id: 7,
            module_id: "rule.height".into(),
            stage: ModuleSubscriptionStage::PreAction,
            verdict: value.verdict,
            override_action: value.override_action.clone(),
            cost: value.cost.clone(),
            notes: value.notes.clone(),
        },
        Some(CausedBy::Action(7)),
    )
    .unwrap();
    assert_eq!(
        stage.journal_height_for_route(),
        hot.journal.events.len() as u64
    );
    assert_eq!(
        stage.journal_height_for_route(),
        2,
        "old base+all events would expose 4"
    );
    // Pricing is a new Hot Stage. Its main and policy inputs start from the
    // retained journal, then grow above maxJ within this same route.
    let mut hot_pricing = TrustedCommandStage::new(&hot).unwrap();
    stage.begin_indexed_module_route(&control).unwrap();
    assert_eq!(
        main_input_height(&stage, &control, &sources, &envelope, &manifest),
        2
    );
    policy_inputs_match_original(
        &mut hot_pricing,
        &mut stage,
        &control,
        &sources,
        &manifest,
        2,
    );
    for expected in [3, 4, 5] {
        let note = ModuleEmit {
            kind: "pricing.note".into(),
            payload: serde_json::json!(expected),
        };
        append_paid_emit(&mut stage, &control, &note);
        hot_pricing.append_event(hot_emit(&note)).unwrap();
        assert_eq!(hot_pricing.journal_height_for_route(), expected);
        assert_eq!(
            main_input_height(&stage, &control, &sources, &envelope, &manifest),
            expected
        );
        policy_inputs_match_original(
            &mut hot_pricing,
            &mut stage,
            &control,
            &sources,
            &manifest,
            expected,
        );
    }
    stage.finish_indexed_module_route(&control).unwrap();
    let (_, prepared) = hot_pricing.prepare_route(Ok(3)).unwrap().unwrap();
    prepared.install(&mut hot).unwrap();
    assert_eq!(
        stage.journal_height_for_route(),
        hot.journal.events.len() as u64
    );
    assert_eq!(
        stage.journal_height_for_route(),
        2,
        "global min would have hidden route-local 3/4/5"
    );
    drop(decision);
    drop(output);
    drop(stage);
    drop(sources);
    drop(control);
    drop(ctx);
    drop(tx);
    drop(owner);
    drop(sink);
    drop(p);
    assert_eq!(memory.used(), 0);
}

// Keep the closed failure variants visible without requiring Debug on paid owners.
fn panic_rule_phase_failure(message: &str, error: RulePhaseFailure) -> ! {
    match error {
        RulePhaseFailure::Fatal(error) => panic!("{message}: Fatal({error:?})"),
        RulePhaseFailure::Vm(error) => panic!("{message}: Vm({:?})", error.failure()),
        RulePhaseFailure::Business(error) => {
            panic!("{message}: Business({:?})", error.into_fatal())
        }
    }
}
