use super::*;
use crate::WorldError;
use crate::world::World;
use crate::world::capability_authorization_command_stage::module_target::PaidModuleSources;
use crate::world::capability_authorization_command_stage::{
    IndexedCommandControl, ModuleVmFailureView, RawCommandWorker, TrustedCommandStage,
};
use crate::world::paged_actions::commands::authorization::tick::module_read_view::ModuleReadView;
use crate::world::paged_actions::{
    PagedActionError, PagedActionWorld,
    tests::{Pages, bootstrap, limits, pages, parent, quota, work},
};
use crate::{Action, ActionEnvelope, WorldEvent, WorldEventBody};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{
    ModuleCallFailure, ModuleCallRequest, ModuleKind, ModuleLimits, ModuleManifest, ModuleOutput,
    ModuleRecord, ModuleRegistry, ModuleRole, ModuleSandbox, ModuleStateUpdate, ModuleSubscription,
    ModuleSubscriptionStage,
};
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use std::{path::Path, sync::atomic::AtomicBool};

struct MustNotCall;

impl ModuleSandbox for MustNotCall {
    fn call(
        &mut self,
        _: &ModuleCallRequest,
    ) -> std::result::Result<ModuleOutput, ModuleCallFailure> {
        panic!("missing artifact must be reported before provider call")
    }
}

fn owner(world: World, pages: &Pages) -> PagedActionWorld<Pages> {
    let owner = bootstrap(world, pages);
    let mut io = quota();
    let mut ctx =
        ControlPageContext::new(&pages.memory, &mut io, work(), 1_000_000, || false).unwrap();
    owner
        .bootstrap_effects(&mut pages.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap()
}

fn envelope() -> ActionEnvelope {
    ActionEnvelope {
        governance_authorization: None,
        committed_recipe_origin: None,
        id: 7,
        action: Action::RegisterAgent {
            agent_id: "new-agent".into(),
            pos: GeoPos::new(0, 0, 0),
        },
    }
}

fn result_event() -> WorldEvent {
    WorldEvent {
        id: 12,
        time: 1,
        caused_by: None,
        body: WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
            module_id: "prior".into(),
            trace_id: "prior-trace".into(),
            state: vec![3, 5, 8],
        }),
    }
}

fn post_action_only_world() -> World {
    let mut world = World::new();
    world.module_registry = Default::default();
    world.state.module_instances.clear();
    world.state.installed_module_targets.clear();
    let manifest = ModuleManifest {
        module_id: "rule.post-action".into(),
        name: "post action route".into(),
        version: "1".into(),
        kind: ModuleKind::Reducer,
        role: ModuleRole::Domain,
        wasm_hash: "a".repeat(64),
        interface_version: "wasm-1".into(),
        exports: vec!["call".into()],
        subscriptions: vec![ModuleSubscription {
            stage: Some(ModuleSubscriptionStage::PostAction),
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
    world
}

fn worker() -> RawCommandWorker<'static> {
    static CANCELLED: AtomicBool = AtomicBool::new(false);
    RawCommandWorker {
        executable: WorkerExecutableV1::FixturePath(Path::new("not-a-worker")),
        limits: WorkerLimitsV1 {
            address_space_bytes: 8 << 20,
            max_request_bytes: 1 << 20,
            max_output_bytes: 2 << 20,
            wall_time_ms: 1_000,
        },
        cancelled: &CANCELLED,
        maximum_owned: 8 << 20,
    }
}

#[test]
fn empty_post_action_route_matches_hot_and_finishes_the_route() {
    let mut world = World::new();
    world.module_registry = Default::default();
    world.state.module_instances.clear();
    world.state.installed_module_targets.clear();
    let action = envelope();
    let event = result_event();
    let mut hot = world.clone();
    let expected = hot
        .route_action_to_modules_with_stage_and_event(
            &action,
            ModuleSubscriptionStage::PostAction,
            Some(&event),
            &mut MustNotCall,
        )
        .unwrap();
    assert_eq!(expected, 0);
    assert!(hot.journal.events.is_empty());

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
        modules: PaidModuleSources {
            modules: ModuleReadView::base(base),
            world_manifest: &base.manifest,
            capabilities: &base.capabilities,
            policies: &base.policies,
            treasury: &base.state.resources,
            read_stock: &read_stock,
        },
    };
    assert_eq!(
        run_post_action_action_route(
            &mut stage,
            &control,
            &sources,
            PostActionRouteRequest {
                envelope: &action,
                result_event: Some(&event),
                maximum: 8 << 20,
            },
            &mut worker(),
        )
        .unwrap_or_else(|_| panic!("empty PostAction route must succeed")),
        expected
    );
    assert!(!control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    stage.begin_indexed_module_route(&control).unwrap();
    stage.finish_indexed_module_route(&control).unwrap();
    let parts = stage.into_indexed_parts().unwrap();
    assert!(parts.events.is_empty());
    drop(parts);
    drop(control);
    drop(ctx);
    drop(tx);
    drop(owner);
    drop(sink);
    drop(p);
    assert_eq!(memory.used(), 0);
}

#[test]
fn post_action_only_manifest_is_selected_and_missing_artifact_matches_hot_failure() {
    let world = post_action_only_world();
    let action = envelope();
    let event = result_event();
    let mut hot = world.clone();
    let before = hot.journal.events.len();
    let hot_error = hot
        .route_action_to_modules_with_stage_and_event(
            &action,
            ModuleSubscriptionStage::PostAction,
            Some(&event),
            &mut MustNotCall,
        )
        .unwrap_err();
    let expected_events = hot.journal.events[before..].to_vec();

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
        modules: PaidModuleSources {
            modules: ModuleReadView::base(base),
            world_manifest: &base.manifest,
            capabilities: &base.capabilities,
            policies: &base.policies,
            treasury: &base.state.resources,
            read_stock: &read_stock,
        },
    };
    let failure = match run_post_action_action_route(
        &mut stage,
        &control,
        &sources,
        PostActionRouteRequest {
            envelope: &action,
            result_event: Some(&event),
            maximum: 8 << 20,
        },
        &mut worker(),
    ) {
        Err(RulePhaseFailure::Vm(failure)) => failure,
        Err(RulePhaseFailure::Fatal(error)) => panic!("unexpected fatal route error: {error:?}"),
        Err(RulePhaseFailure::Business(error)) => {
            panic!("unexpected business route error: {:?}", error.into_fatal())
        }
        Ok(invoked) => panic!("PostAction-only module was not invoked: {invoked}"),
    };
    match hot_error {
        WorldError::ModuleCallFailed {
            module_id,
            trace_id,
            code,
            detail,
        } => {
            let actual = failure.failure();
            assert_eq!(actual.module_id, module_id);
            assert_eq!(actual.trace_id, trace_id);
            assert_eq!(actual.code, code);
            assert_eq!(actual.detail, detail);
        }
        other => panic!("unexpected Hot PostAction error: {other:?}"),
    }
    assert!(!control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    let parts = stage.into_indexed_parts().unwrap();
    assert_eq!(parts.events, expected_events);
    assert!(
        parts
            .events
            .iter()
            .all(|event| !matches!(&event.body, WorldEventBody::RuleDecisionRecorded(_)))
    );
    drop(parts);
    drop(failure);
    drop(control);
    drop(ctx);
    drop(tx);
    drop(owner);
    drop(sink);
    drop(p);
    assert_eq!(memory.used(), 0);
}
