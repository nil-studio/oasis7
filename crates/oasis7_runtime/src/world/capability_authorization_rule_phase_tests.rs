//! Component/real empty-route banks, not a full tick or worker-success claim.
use super::*;
use crate::RuleDecisionMergeError;
use crate::world::World;
use crate::world::capability_authorization_command_stage::ModuleVmFailureView;
use crate::world::paged_actions::commands::authorization::tick::module_read_view::ModuleReadView;
use crate::world::paged_actions::{
    PagedActionWorld,
    tests::{Pages, bootstrap, limits, owner_world, pages, parent, quota, work},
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
    let mut base_world = World::new();
    base_world.module_registry = Default::default();
    base_world.state.module_instances.clear();
    base_world.state.installed_module_targets.clear();
    for action in [
        action(9),
        Action::RegisterAgent {
            agent_id: "new".into(),
            pos: GeoPos::new(0, 0, 0),
        },
    ] {
        let mut world = base_world.clone();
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
        let base = owner_world(&owner);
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
            modules: PaidModuleSources {
                modules: ModuleReadView::base(base),
                world_manifest: &base.manifest,
                capabilities: base.capabilities(),
                policies: base.policies(),
                journal_height: base.journal.events.len() as u64,
                treasury: &base.state.resources,
                read_stock: &read_stock,
            },
            journal_limit: 8192,
            read_reducer_state: &|_, _| Ok(None),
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
        let post = run_post_action_subscription_pass(
            &mut stage,
            &control,
            &sources,
            PostActionRouteRequest {
                envelope: &envelope,
                result_event: None,
                maximum: 8 << 20,
            },
            &mut worker,
        )
        .unwrap_or_else(|error| panic_rule_phase_failure("empty PostAction failed", error));
        assert_eq!(post, 0);
        let parts = stage.into_indexed_parts().unwrap();
        assert!(parts.events.is_empty(), "empty Rule phase emitted an audit");
        drop(parts);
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
    let base = owner_world(&owner);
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
        modules: PaidModuleSources {
            modules: ModuleReadView::base(base),
            world_manifest: &base.manifest,
            capabilities: base.capabilities(),
            policies: base.policies(),
            journal_height: base.journal.events.len() as u64,
            treasury: &base.state.resources,
            read_stock: &read_stock,
        },
        journal_limit: 8192,
        read_reducer_state: &|_, _| Ok(None),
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

#[test]
fn route_observes_untrimmed_local_events_between_retained_prefixes() {
    let journal = RouteJournal {
        entry_retained: 2,
        tick_start: 31,
        maximum: 3,
    };
    let general = journal.next_route(31);
    assert_eq!(general.height(31), 2);
    assert_eq!(general.height(34), 5);
    let pricing = journal.next_route(35);
    assert_eq!(pricing.height(35), 3);
    assert_eq!(pricing.height(37), 5);
    let post_action = journal.next_route(38);
    assert_eq!(post_action.height(38), 3);
}
