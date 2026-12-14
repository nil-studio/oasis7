use super::*;
use crate::domains::monetary::StagedRuleFeeSettlement;
use crate::world::capability_authorization_command_stage::IndexedCommandControl;
use crate::world::paged_actions::tests::{
    bootstrap, limits, owner_world, pages, parent, quota, work,
};
use crate::{
    CausedBy, DomainEvent, RejectReason, ResourceDelta, RuleDecision, World, WorldEventBody,
};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_domain_types::rule_settlement::RuleActionDisposition;
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use std::{path::Path, sync::atomic::AtomicBool};

const MAX: usize = 8 << 20;

fn fixture() -> World {
    let mut world = World::new();
    world.module_registry = Default::default();
    world.state.module_instances.clear();
    world.state.installed_module_targets.clear();
    world.state.resources.insert(ResourceKind::Data, 5);
    world.state.gameplay_policy.forbidden_location_ids = vec!["4:0:0".into()];
    let agent = crate::AgentCell::new(
        crate::agent_state::AgentState::new("actor", GeoPos::new(0, 0, 0)),
        0,
    );
    world.state.agents.insert("actor".into(), agent);
    for to in [4, 5] {
        world.submit_action(Action::MoveAgent {
            agent_id: "actor".into(),
            to: GeoPos::new(to, 0, 0),
        });
    }
    let corpus: Vec<Action> = serde_json::from_str(include_str!(
        "../../../oasis7_agent_api/src/world_action/test_data/action_serde_legacy_v1/action-all-variants-v1.json"
    )).unwrap();
    let claim = corpus
        .into_iter()
        .find(|action| matches!(action, Action::ClaimAgent { .. }))
        .unwrap();
    world.submit_action(claim);
    world.submit_action(Action::MoveAgent {
        agent_id: "actor".into(),
        to: GeoPos::new(6, 0, 0),
    });
    world
}

fn decision(action_id: u64, verdict: RuleVerdict, delta: i64, notes: Vec<String>) -> RuleDecision {
    RuleDecision {
        action_id,
        verdict,
        override_action: None,
        cost: ResourceDelta {
            entries: BTreeMap::from([(ResourceKind::Data, delta)]),
        },
        notes,
    }
}

#[test]
fn private_rule_fifo_preserves_hot_movement_fee_rejection_and_accepted_order() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let pages = pages(&memory);
    let owner = bootstrap(fixture(), &pages);
    let mut io_budget = quota();
    let mut ctx =
        ControlPageContext::new(&memory, &mut io_budget, work(), 1_000_000, || false).unwrap();
    let owner = owner
        .bootstrap_effects(&mut pages.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap();
    let roots = owner.roots().clone();
    let mut tx =
        ExecutionTransaction::begin(parent(roots.clone()), [8; 32], &pages, &memory, limits())
            .unwrap();
    let mut sink = pages.clone();
    let control =
        IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, MAX).unwrap();
    let mut frame = TickFrame::begin(&owner, &control).unwrap();
    let base = owner_world(&owner);
    let mut hot = base.clone();
    hot.state.time = frame.clock.time();
    let treasury = &base.state.resources;
    let forbidden = &base.state.gameplay_policy.forbidden_location_ids;

    let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
    let general = decision(front.original.id, RuleVerdict::Allow, -2, vec![]);
    let with_distance = decision(front.original.id, RuleVerdict::Allow, -9, vec![]);
    let outcome = control
        .with_io(|_, _, _, ctx| {
            PaidRuleOutcome::from_decision_for_test(&with_distance, MAX, ctx)?
                .with_general_for_test(&general, MAX, ctx)
        })
        .unwrap();
    let expected_movement = hot.action_to_event(&front.original).unwrap();
    let WorldEventBody::Domain(DomainEvent::ActionRejected { .. }) = &expected_movement else {
        panic!("native forbidden movement");
    };
    hot.apply_rule_fee_settlement(&StagedRuleFeeSettlement {
        general: &general.cost,
        with_distance: &with_distance.cost,
        disposition: RuleActionDisposition::RejectedMovement,
    })
    .unwrap();
    let settled = frame
        .settle_front_rule(&front, &outcome, treasury, forbidden, MAX, None)
        .unwrap();
    assert!(settled.rejection.is_none());
    let movement = settled.movement.as_ref().unwrap();
    assert_eq!(
        WorldEventBody::Domain(movement.event().clone()),
        expected_movement
    );
    let expected_id = hot
        .append_event(expected_movement, Some(CausedBy::Action(front.original.id)))
        .unwrap();
    let movement = frame
        .dispatch_settled_action(&front, &mut Some(settled), MAX)
        .unwrap()
        .expect("priced movement must use the original prepared body");
    assert_eq!(movement.result().id, expected_id);
    assert!(!movement.has_replacement());
    assert!(movement.route_before_post_action());
    assert_eq!(hot.state.resources[&ResourceKind::Data], 3);

    let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
    let fee = decision(front.original.id, RuleVerdict::Allow, -4, vec![]);
    let outcome = control
        .with_io(|_, _, _, ctx| PaidRuleOutcome::from_decision_for_test(&fee, MAX, ctx))
        .unwrap();
    let rejected = frame
        .settle_front_rule(&front, &outcome, treasury, forbidden, MAX, None)
        .unwrap();
    let result = rejected.rejection.unwrap();
    assert!(rejected.movement.is_none());
    let deficits = fee.cost.deficits(&hot.state.resources);
    assert!(!deficits.is_empty());
    let expected = hot
        .append_event(
            WorldEventBody::Domain(DomainEvent::ActionRejected {
                action_id: front.original.id,
                reason: RejectReason::InsufficientResources { deficits },
            }),
            Some(CausedBy::Action(front.original.id)),
        )
        .unwrap();
    assert_eq!(result.id, expected);

    let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
    let denied = decision(
        front.original.id,
        RuleVerdict::Deny,
        -8,
        vec!["native denial".into()],
    );
    let outcome = control
        .with_io(|_, _, _, ctx| PaidRuleOutcome::from_decision_for_test(&denied, MAX, ctx))
        .unwrap();
    let actual = frame
        .settle_front_rule(&front, &outcome, treasury, forbidden, MAX, None)
        .unwrap();
    let terminal = frame
        .dispatch_settled_action(&front, &mut Some(actual), MAX)
        .unwrap()
        .expect("native Rule rejection is already journaled");
    assert!(!terminal.route_before_post_action());
    let result = terminal.result();
    hot.append_action_accepted_event(&front.original).unwrap();
    let expected = hot
        .append_event(
            WorldEventBody::Domain(DomainEvent::ActionRejected {
                action_id: front.original.id,
                reason: RejectReason::RuleDenied {
                    notes: denied.notes,
                },
            }),
            Some(CausedBy::Action(front.original.id)),
        )
        .unwrap();
    assert_eq!(result.id, expected);
    let stage = frame.commands.stage.as_ref().unwrap();
    let (_, paid_treasury, paid_events) = stage.indexed_lifecycle_fields_for_test();
    assert_eq!(paid_events[result.index].id, expected);
    assert_eq!(paid_events, hot.journal.events.as_slice());
    assert_eq!(paid_treasury.get(&ResourceKind::Data), Some(&3));

    let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
    let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
    let cancelled = AtomicBool::new(false);
    let mut worker = RawCommandWorker {
        executable: WorkerExecutableV1::FixturePath(Path::new("no-module-selected")),
        limits: WorkerLimitsV1 {
            address_space_bytes: MAX as u64,
            max_request_bytes: MAX as u64,
            max_output_bytes: MAX as u64,
            wall_time_ms: 1000,
        },
        cancelled: &cancelled,
        maximum_owned: MAX,
    };
    let actual = frame
        .run_and_settle_front_rule(
            &front,
            TickRulePrefix {
                treasury,
                read_reducer_state: &no_reducer,
            },
            &mut worker,
            forbidden,
            MAX,
        )
        .unwrap_or_else(|_| panic!("real empty-selector ordinary Rule"));
    assert!(actual.final_action.is_none());
    assert!(actual.rejection.is_none());
    assert!(matches!(
        actual.movement.as_ref().unwrap().event(),
        DomainEvent::AgentMoved { .. }
    ));
    let original = frame
        .dispatch_settled_action(&front, &mut Some(actual), MAX)
        .unwrap()
        .expect("native Move publishes the prepared selected body");
    assert!(
        frame
            .run_settled_post_action(
                &front,
                original,
                TickRulePrefix {
                    treasury,
                    read_reducer_state: &no_reducer,
                },
                &mut worker,
                MAX,
            )
            .is_ok()
    );
    assert!(frame.next_governance_front(MAX, MAX).unwrap().is_none());
    assert_eq!(owner.roots(), &roots);
    assert_eq!(base.state.resources[&ResourceKind::Data], 5);
}

#[test]
fn service_replacement_preserves_the_original_id_and_aborts_without_driver_admission() {
    use super::super::build_factory::tests::with_frame;

    let world = fixture();
    let treasury = world.state.resources.clone();
    let replacement = Action::WorldServiceIntent {
        request: serde_json::json!({}),
    };
    with_frame(
        world,
        || false,
        |frame, _| {
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let settled = frame
                .settle_rule_override_for_test(&front, replacement.clone(), &treasury, MAX)
                .unwrap();
            let envelope = frame.admitted_rule_action(&front, &settled).unwrap();
            assert_eq!(envelope.action, replacement);
            assert_eq!(envelope.id, front.original.id);
            let mut selection = Some(settled);
            let Err(PagedActionError::Effects(error)) =
                frame.dispatch_settled_action(&front, &mut selection, MAX)
            else {
                panic!("service replacement must require driver admission");
            };
            assert!(
                matches!(error.world_error(),Some(crate::WorldError::DistributedValidationFailed{reason}) if reason==crate::world::event_processing::SERVICE_ADMISSION_REQUIRED)
            );
            assert!(selection.is_none());
            frame
                .control
                .with_io(|_, _, _, ctx| assert!(ctx.is_poisoned()));
        },
    );
}

#[test]
fn published_post_action_refuses_a_same_pool_same_action_id_twin() {
    use super::super::build_factory::tests::with_frame;
    use oasis7_proto::memory_budget::MemoryClass;

    let world = fixture();
    let treasury = world.state.resources.clone();
    with_frame(
        world,
        || false,
        |frame, memory| {
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let twin = FrontData {
                original: memory
                    .reserve(1024, MemoryClass::Ordinary)
                    .unwrap()
                    .retain((*front.original).clone()),
            };
            let settled = frame
                .settle_rule_override_for_test(
                    &front,
                    Action::MoveAgent {
                        agent_id: "actor".into(),
                        to: GeoPos::new(5, 0, 0),
                    },
                    &treasury,
                    MAX,
                )
                .unwrap();
            let original = frame
                .dispatch_settled_action(&front, &mut Some(settled), MAX)
                .unwrap()
                .expect("native Move publishes the prepared selected body");
            let cancelled = AtomicBool::new(false);
            let mut worker = RawCommandWorker {
                executable: WorkerExecutableV1::FixturePath(Path::new("no-post-action-module")),
                limits: WorkerLimitsV1 {
                    address_space_bytes: MAX as u64,
                    max_request_bytes: MAX as u64,
                    max_output_bytes: MAX as u64,
                    wall_time_ms: 1000,
                },
                cancelled: &cancelled,
                maximum_owned: MAX,
            };
            let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
            let result = frame.run_settled_post_action(
                &twin,
                original,
                TickRulePrefix {
                    treasury: &treasury,
                    read_reducer_state: &no_reducer,
                },
                &mut worker,
                MAX,
            );
            assert!(result.is_err());
            frame
                .control
                .with_io(|_, _, _, ctx| assert!(ctx.is_poisoned()));
        },
    );
}

#[test]
fn native_rule_denial_cannot_be_reused_as_factory_admission() {
    use super::super::build_factory::tests::with_frame;

    let mut world = World::new();
    world.submit_action(Action::PauseFactoryProduction {
        requester_agent_id: "operator".into(),
        factory_id: "factory".into(),
        reason: "pause".into(),
    });
    let treasury = world.state.resources.clone();
    with_frame(
        world,
        || false,
        |frame, _| {
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let denied = decision(front.original.id, RuleVerdict::Deny, -1, Vec::new());
            let outcome = frame
                .control
                .with_io(|_, _, _, ctx| PaidRuleOutcome::from_decision_for_test(&denied, MAX, ctx))
                .unwrap();
            let terminal = frame
                .settle_front_rule(&front, &outcome, &treasury, &[], MAX, None)
                .unwrap();
            let index = terminal.rejection.as_ref().unwrap().index;
            let stage = frame.commands.stage.as_ref().unwrap();
            let before = stage.private_event_count();
            assert!(matches!(
                stage.indexed_lifecycle_fields_for_test().2[index].body,
                WorldEventBody::Domain(DomainEvent::ActionRejected {
                    reason: RejectReason::RuleDenied { .. },
                    ..
                })
            ));
            assert!(matches!(
                frame.publish_factory_service(&front, terminal, MAX),
                Err(PagedActionError::Invalid("settled Rule action source"))
            ));
            assert_eq!(
                frame.commands.stage.as_ref().unwrap().private_event_count(),
                before
            );
        },
    );
}

#[test]
fn missing_native_rule_module_preserves_the_business_error_and_aborts_the_fifo() {
    use super::super::build_factory::tests::with_frame;
    use crate::world::capability_authorization_command_stage::ModuleBusinessFailureView;
    use oasis7_formal_protocol::incremental_execution::ExecutionError;

    let mut world = fixture();
    world
        .module_registry
        .active
        .insert("missing-rule".into(), "v1".into());
    let treasury = world.state.resources.clone();
    with_frame(
        world,
        || false,
        |frame, _| {
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
            let cancelled = AtomicBool::new(false);
            let mut worker = RawCommandWorker {
                executable: WorkerExecutableV1::FixturePath(Path::new("no-worker-needed")),
                limits: WorkerLimitsV1 {
                    address_space_bytes: MAX as u64,
                    max_request_bytes: MAX as u64,
                    max_output_bytes: MAX as u64,
                    wall_time_ms: 1000,
                },
                cancelled: &cancelled,
                maximum_owned: MAX,
            };
            let Err(RulePhaseFailure::Business(error)) = frame.run_and_settle_front_rule(
                &front,
                TickRulePrefix {
                    treasury: &treasury,
                    read_reducer_state: &no_reducer,
                },
                &mut worker,
                &[],
                MAX,
            ) else {
                panic!("the native missing-record diagnostic must remain a business error");
            };
            assert!(matches!(
                error.world_error(),
                crate::WorldError::ModuleChangeInvalid { reason }
                    if reason == "module record missing missing-rule@v1"
            ));
            frame.control.with_io(|tx, _, _, ctx| {
                assert!(ctx.is_poisoned());
                assert!(matches!(
                    tx.contribute(|_| Ok::<(), PagedActionError>(())),
                    Err(PagedActionError::Execution(ExecutionError::Aborted))
                ));
            });
        },
    );
}

#[test]
fn late_rule_replacement_cannot_invoke_an_economy_guest() {
    use super::super::build_factory::tests::with_frame;
    let world = fixture();
    let treasury = world.state.resources.clone();
    let replacement = Action::ScheduleRecipeWithModule {
        requester_agent_id: "actor".into(),
        factory_id: "factory".into(),
        module_id: "absent".into(),
        recipe_id: "recipe".into(),
        desired_batches: 1,
        deterministic_seed: 0,
    };
    with_frame(
        world,
        || false,
        |frame, _| {
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let settled = frame
                .settle_rule_override_for_test(&front, replacement, &treasury, MAX)
                .unwrap();
            let mut selection = Some(settled);
            assert!(
                frame
                    .dispatch_settled_action(&front, &mut selection, MAX)
                    .unwrap()
                    .is_some()
            );
            assert!(selection.is_none());
        },
    );
}
