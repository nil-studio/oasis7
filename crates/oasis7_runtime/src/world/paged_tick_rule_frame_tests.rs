use super::*;
use crate::world::paged_actions::tests::{Pages, bootstrap, limits, pages, parent, quota, work};
use crate::{Action, ActionEnvelope, ResourceDelta, RuleDecision, RuleVerdict, World};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use std::{path::Path, sync::atomic::AtomicBool};

fn owner(world: World, pages: &Pages) -> crate::world::paged_actions::PagedActionWorld<Pages> {
    let owner = bootstrap(world, pages);
    let mut quota = quota();
    let mut ctx =
        ControlPageContext::new(&pages.memory, &mut quota, work(), 1_000_000, || false).unwrap();
    owner
        .bootstrap_effects(&mut pages.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap()
}

#[test]
fn native_rule_frame_reuses_one_stage_and_its_event_prefix_without_touching_owner() {
    let mut world = World::new();
    world.module_registry = Default::default();
    world.state.module_instances.clear();
    world.state.installed_module_targets.clear();
    world.pending_actions.push_back(ActionEnvelope {
        id: 8,
        action: Action::RegisterAgent {
            agent_id: "first".into(),
            pos: GeoPos::new(0, 0, 0),
        },
        governance_authorization: None,
        committed_recipe_origin: None,
    });
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let pages = pages(&memory);
    let owner = owner(world, &pages);
    let before = owner.roots().clone();
    let mut quota = quota();
    let mut ctx =
        ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, || false).unwrap();
    let mut tx =
        ExecutionTransaction::begin(parent(before.clone()), [8; 32], &pages, &memory, limits())
            .unwrap();
    let mut sink = pages.clone();
    let control = crate::world::capability_authorization_command_stage::IndexedCommandControl::new(
        &mut tx,
        &pages,
        &mut sink,
        &mut ctx,
        8192,
        1 << 20,
    )
    .unwrap();
    let mut frame = TickFrame::begin(&owner, &control).unwrap();
    assert!(frame.commands.stage.is_none());
    let front = frame.next_front(1 << 20).unwrap().unwrap();
    let cancelled = AtomicBool::new(false);
    let mut worker = RawCommandWorker {
        executable: WorkerExecutableV1::FixturePath(Path::new("must-not-open-empty-rule-worker")),
        limits: WorkerLimitsV1 {
            address_space_bytes: 8 << 20,
            max_request_bytes: 1 << 20,
            max_output_bytes: 1 << 20,
            wall_time_ms: 1000,
        },
        cancelled: &cancelled,
        maximum_owned: 1 << 20,
    };
    let treasury = BTreeMap::from([(ResourceKind::Data, 12), (ResourceKind::Electricity, 8)]);
    let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
    let prefix = || TickRulePrefix {
        treasury: &treasury,
        latest_manifest: None,
        read_reducer_state: &no_reducer,
    };
    let outcome = frame
        .run_front_rule_phases(&front, None, prefix(), &mut worker, 1 << 20)
        .unwrap_or_else(|_| panic!("empty native Rule route"));
    assert_eq!(outcome.decision().verdict, RuleVerdict::Allow);
    assert_eq!(outcome.decision().action_id, front.original.id);
    assert!(
        frame
            .apply_final_rule_fee(&front, None, &outcome, None, &treasury)
            .unwrap()
            .is_none()
    );

    let decision = RuleDecision {
        action_id: front.original.id,
        verdict: RuleVerdict::Modify,
        override_action: Some(Action::QueryObservation {
            agent_id: "first".into(),
        }),
        cost: ResourceDelta::default(),
        notes: vec![],
    };
    let modified = control
        .with_io(|_, _, _, ctx| PaidRuleOutcome::from_decision_for_test(&decision, 1 << 20, ctx))
        .unwrap();
    let final_action = frame
        .prepare_final_rule_action(&front, &modified, 1 << 20)
        .unwrap()
        .unwrap();
    assert_eq!(final_action.envelope().id, front.original.id);
    assert_eq!(
        frame.commands.stage.as_ref().unwrap().private_event_count(),
        1
    );
    assert_eq!(
        frame
            .run_private_post_event(0, None, prefix(), &mut worker, 1 << 20)
            .unwrap_or_else(|_| panic!("empty native PostEvent route")),
        0,
    );
    assert_eq!(
        frame
            .run_front_post_action(
                &front,
                Some(&final_action),
                None,
                prefix(),
                &mut worker,
                1 << 20
            )
            .unwrap_or_else(|_| panic!("empty native PostAction route")),
        0,
    );
    assert_eq!(
        frame.commands.stage.as_ref().unwrap().private_event_count(),
        1
    );
    assert!(
        crate::world::paged_actions::tests::owner_world(&owner)
            .journal
            .events
            .is_empty()
    );
    assert_eq!(owner.roots(), &before);
    assert!(!control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    let missing = frame.run_front_post_action(
        &front,
        Some(&final_action),
        Some(1),
        prefix(),
        &mut worker,
        1 << 20,
    );
    assert!(matches!(
        missing,
        Err(RulePhaseFailure::Fatal(PagedActionError::Invalid(
            "private Tick event index"
        )))
    ));
    assert!(control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    assert_eq!(owner.roots(), &before);
}
