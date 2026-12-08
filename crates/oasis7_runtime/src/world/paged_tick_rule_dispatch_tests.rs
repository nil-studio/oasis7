//! Actual Frame Rule consumer and its original Hot oracle. This is not complete E.
use super::*;
use crate::world::capability_authorization_command_stage::IndexedCommandControl;
use crate::world::paged_actions::{
    PagedActionWorld,
    tests::{Pages, bootstrap, limits, pages, parent, quota, work},
};
use crate::{Action, ActionEnvelope, CausedBy, World, WorldEventBody};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{ModuleCallFailure, ModuleCallRequest, ModuleOutput, ModuleSandbox};
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use std::{path::Path, sync::atomic::AtomicBool};

struct MustNotCall;
impl ModuleSandbox for MustNotCall {
    fn call(&mut self, _: &ModuleCallRequest) -> Result<ModuleOutput, ModuleCallFailure> {
        panic!("empty route must not invoke a provider")
    }
}
fn worker() -> RawCommandWorker<'static> {
    static CANCELLED: AtomicBool = AtomicBool::new(false);
    RawCommandWorker {
        executable: WorkerExecutableV1::FixturePath(Path::new("not-a-worker")),
        limits: WorkerLimitsV1 {
            address_space_bytes: 8 << 20,
            max_request_bytes: 1 << 20,
            max_output_bytes: 2 << 20,
            wall_time_ms: 1000,
        },
        cancelled: &CANCELLED,
        maximum_owned: 8 << 20,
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
fn envelope(id: u64, action: Action) -> ActionEnvelope {
    ActionEnvelope {
        id,
        action,
        governance_authorization: None,
        committed_recipe_origin: None,
    }
}
#[test]
fn actual_front_rule_pass_matches_hot_then_joins_latest_actor_publication() {
    let memory = MemoryBudget::new(512 << 20, 0).unwrap();
    let p = pages(&memory);
    let mut world = World::new();
    world.module_registry = Default::default();
    world.state.module_instances.clear();
    world.state.installed_module_targets.clear();
    for (index, action) in [
        Action::RegisterAgent {
            agent_id: "new".into(),
            pos: GeoPos::new(0, 0, 0),
        },
        Action::MoveAgent {
            agent_id: "new".into(),
            to: GeoPos::new(7, 8, 9),
        },
        Action::MoveAgent {
            agent_id: "missing".into(),
            to: GeoPos::new(7, 8, 9),
        },
    ]
    .into_iter()
    .enumerate()
    {
        world
            .pending_actions
            .push_back(envelope(index as u64 + 1, action));
    }
    // The real bootstrap moves the original queue into the indexed owner.
    // Retain its independent fixture copy for the original Hot queue consumer.
    let hot_pending = world.pending_actions.clone();
    let owner = owner(world, &p);
    let mut hot = owner.state().world.clone();
    hot.pending_actions = hot_pending;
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
    let mut frame = TickFrame::begin(&owner, &control).unwrap_or_else(|_| panic!("begin"));
    hot.state.time = frame.clock.time();
    let mut count = 0;
    while let Some(front) = frame.next_front(8 << 20).unwrap() {
        assert_eq!(hot.pending_actions.pop_front().unwrap(), *front.original);
        frame.validate_front_governance(&front, 8 << 20).unwrap();
        let expected = hot
            .evaluate_rule_decisions(&front.original, &mut MustNotCall)
            .unwrap();
        let outcome = frame
            .run_front_rule_phases(&front, None, &mut worker(), 8 << 20)
            .unwrap_or_else(|_| panic!("empty real Frame Rule pass"));
        assert_eq!(outcome.decision(), &expected.0);
        assert_eq!(outcome.movement_rejection_cost(), expected.1.as_ref());
        assert_eq!(
            frame
                .commands
                .stage
                .as_ref()
                .unwrap()
                .indexed_events_for_test(),
            hot.journal.events.as_slice()
        );
        let modified = frame
            .prepare_final_rule_action(&front, &outcome, 8 << 20)
            .unwrap();
        assert!(modified.is_none());
        let movement = if matches!(front.original.action, Action::MoveAgent { .. }) {
            frame
                .prepare_core_actor_body(&front.original, &[], 8 << 20)
                .unwrap()
        } else {
            None
        };
        assert!(
            frame
                .apply_final_rule_fee(
                    &front.original,
                    &outcome,
                    movement.as_ref().map(|body| body.event())
                )
                .unwrap()
                .is_none()
        );
        let body = hot.action_to_event(&front.original).unwrap();
        hot.preflight_domain_event(&body).unwrap();
        hot.append_action_accepted_event(&front.original).unwrap();
        let expected_id = hot
            .append_event(body, Some(CausedBy::Action(front.original.id)))
            .unwrap();
        let prepared = frame
            .prepare_actor_dispatch(&front, None, &[], 8 << 20)
            .unwrap()
            .unwrap();
        assert_eq!(
            frame
                .publish_actor_dispatch(&front, prepared, 8 << 20)
                .unwrap(),
            expected_id
        );
        assert_eq!(
            frame
                .commands
                .stage
                .as_ref()
                .unwrap()
                .indexed_events_for_test(),
            hot.journal.events.as_slice()
        );
        let result_index = frame
            .commands
            .stage
            .as_ref()
            .unwrap()
            .indexed_published_event_count(&control)
            .unwrap()
            - 1;
        let expected_result = hot.journal.events.last().unwrap().clone();
        let expected_invocations = hot
            .route_action_to_modules_with_stage_and_event(
                &front.original,
                oasis7_wasm_abi::ModuleSubscriptionStage::PostAction,
                Some(&expected_result),
                &mut MustNotCall,
            )
            .unwrap();
        assert_eq!(
            frame
                .run_front_post_action(&front, None, Some(result_index), &mut worker(), 8 << 20,)
                .unwrap_or_else(|_| panic!("actual Frame PostAction route")),
            expected_invocations
        );
        assert_eq!(
            frame
                .commands
                .stage
                .as_ref()
                .unwrap()
                .indexed_events_for_test(),
            hot.journal.events.as_slice()
        );
        count += 1;
    }
    assert_eq!(count, 3);
    assert!(hot.journal.events.iter().any(|event| matches!(
        event.body,
        WorldEventBody::Domain(crate::DomainEvent::AgentMoved { .. })
    )));
    assert!(!owner.state().world.state.agents.contains_key("new"));
    drop(frame);
    drop(control);
    drop(ctx);
    drop(tx);
    drop(owner);
    drop(sink);
    drop(p);
    assert_eq!(memory.used(), 0);
}
#[test]
fn invalid_resolved_envelope_fails_before_any_rule_route_or_audit() {
    for foreign_pool in [false, true] {
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let p = pages(&memory);
        let action = Action::RegisterAgent {
            agent_id: "new".into(),
            pos: GeoPos::new(0, 0, 0),
        };
        let mut world = World::new();
        world.pending_actions.push_back(envelope(7, action.clone()));
        let owner = owner(world, &p);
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
        let mut frame = TickFrame::begin(&owner, &control).unwrap_or_else(|_| panic!("begin"));
        let front = frame.next_front(8 << 20).unwrap().unwrap();
        let other = MemoryBudget::new(32 << 20, 0).unwrap();
        let mut other_io = quota();
        let mut other_ctx =
            ControlPageContext::new(&other, &mut other_io, work(), 1_000_000, || false).unwrap();
        let resolved = if foreign_pool {
            other_ctx
                .clone_override_action_envelope(&action, 7, 8 << 20)
                .unwrap()
        } else {
            control
                .with_io(|_, _, _, ctx| ctx.clone_override_action_envelope(&action, 8, 8 << 20))
                .unwrap()
        };
        assert!(
            frame
                .run_front_rule_phases(&front, Some(&resolved), &mut worker(), 8 << 20)
                .is_err()
        );
        assert!(control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
        assert!(
            control
                .with_io(|tx, _, _, _| tx.contribute(|_| Ok::<(), PagedActionError>(())))
                .is_err()
        );
        assert!(
            frame
                .commands
                .stage
                .as_ref()
                .unwrap()
                .indexed_events_for_test()
                .is_empty()
        );
    }
}
