//! Real private branch composition against the independent original Hot path.
use super::*;
use crate::agent_cell::AgentCell;
use crate::agent_state::AgentState;
use crate::world::capability_authorization_command_stage::IndexedCommandControl;
use crate::world::paged_actions::{
    PagedActionWorld,
    tests::{Pages, bootstrap, limits, owner_world, pages, parent, quota, work},
};
use crate::{Action, ActionEnvelope, World};
use oasis7_agent_api::world_action::{BodyKernelView, GeoPos};
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::control_page_cbor::{ControlPageContext, OwnedTickEnvelope};

fn owner(world: World, p: &Pages) -> PagedActionWorld<Pages> {
    let owner = bootstrap(world, p);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&p.memory, &mut io, work(), 1_000_000, || false).unwrap();
    owner
        .bootstrap_effects(&mut p.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap()
}
fn original(id: u64, action: Action) -> ActionEnvelope {
    ActionEnvelope {
        id,
        action,
        governance_authorization: None,
        committed_recipe_origin: None,
    }
}
fn accepted_original() -> Action {
    let corpus: Vec<Action> = serde_json::from_str(include_str!("../../../oasis7_agent_api/src/world_action/test_data/action_serde_legacy_v1/action-all-variants-v1.json")).unwrap();
    corpus
        .into_iter()
        .find(|action| matches!(action, Action::ClaimAgent { .. }))
        .unwrap()
}
#[test]
fn actual_actor_branch_preserves_original_accepted_and_latest_cross_family_results() {
    let memory = MemoryBudget::new(512 << 20, 0).unwrap();
    let p = pages(&memory);
    let mut world = World::new();
    let mut actor = AgentState::new("actor", GeoPos::new(0, 0, 0));
    actor.body_view = BodyKernelView {
        mass_kg: 100,
        radius_cm: 10,
        thrust_limit: 100,
        cross_section_cm2: 100,
    };
    world
        .state
        .agents
        .insert("actor".into(), AgentCell::new(actor, 0));
    world.state.materials.insert("compat".into(), 3);
    world.state.material_ledgers.clear();
    let view = world.state.agents["actor"].state.body_view.clone();
    let actions = [
        Action::RegisterAgent {
            agent_id: "new".into(),
            pos: GeoPos::new(0, 0, 0),
        },
        Action::MoveAgent {
            agent_id: "new".into(),
            to: GeoPos::new(4, 5, 6),
        },
        Action::MoveAgent {
            agent_id: "missing".into(),
            to: GeoPos::new(4, 5, 6),
        },
        Action::EmitBodyAttributes {
            agent_id: "actor".into(),
            view: view.clone(),
            reason: "latest".into(),
        },
        Action::EmitBodyAttributes {
            agent_id: "missing".into(),
            view,
            reason: "missing".into(),
        },
        Action::ExpandBodyInterface {
            agent_id: "new".into(),
            interface_module_item_id: "absent".into(),
        },
        Action::ExpandBodyInterface {
            agent_id: "missing".into(),
            interface_module_item_id: "absent".into(),
        },
        Action::RegisterAgent {
            agent_id: "new".into(),
            pos: GeoPos::new(9, 9, 9),
        },
        accepted_original(),
    ];
    for (index, action) in actions.into_iter().enumerate() {
        world
            .pending_actions
            .push_back(original(index as u64 + 1, action));
    }
    // The real bootstrap moves the original queue into the indexed owner.
    // Retain its independent fixture copy for the original Hot queue consumer.
    let hot_pending = world.pending_actions.clone();
    let owner = owner(world, &p);
    let mut hot = owner_world(&owner).clone();
    hot.pending_actions = hot_pending;
    let mut io = quota();
    let cancel: Box<dyn FnMut() -> bool> = Box::new(|| false);
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, cancel).unwrap();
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
        let queued = hot.pending_actions.pop_front().unwrap();
        assert_eq!(queued, *front.original);
        let rewritten = match &front.original.action {
            Action::MoveAgent { agent_id, .. } if agent_id == "missing" => {
                Some(Action::EmitBodyAttributes {
                    agent_id: "actor".into(),
                    view: hot.state.agents["actor"].state.body_view.clone(),
                    reason: "cross-family".into(),
                })
            }
            Action::ClaimAgent { .. } => Some(Action::MoveAgent {
                agent_id: "new".into(),
                to: GeoPos::new(7, 8, 9),
            }),
            _ => None,
        };
        let override_action = rewritten.as_ref().map(|action| {
            control
                .with_io(|_, _, _, ctx| {
                    ctx.clone_override_action_envelope(action, front.original.id, 8 << 20)
                })
                .unwrap()
        });
        let final_envelope = override_action
            .as_ref()
            .map_or(&*front.original, OwnedTickEnvelope::envelope);
        let expected_body = hot.action_to_event(final_envelope).unwrap();
        hot.preflight_domain_event(&expected_body).unwrap();
        hot.append_action_accepted_event(&front.original).unwrap();
        let expected_id = hot
            .append_event(expected_body, Some(CausedBy::Action(front.original.id)))
            .unwrap();
        let prepared = frame
            .prepare_actor(&front, override_action.as_ref(), &[], 8 << 20)
            .unwrap()
            .unwrap();
        let result = frame
            .publish_actor_action(&front, prepared, 8 << 20)
            .unwrap();
        assert_eq!(result.id, expected_id);
        assert_eq!(
            frame
                .commands
                .stage
                .as_ref()
                .unwrap()
                .indexed_lifecycle_fields_for_test()
                .2[result.index]
                .id,
            expected_id,
        );
        assert_eq!(
            frame
                .commands
                .stage
                .as_ref()
                .unwrap()
                .indexed_lifecycle_fields_for_test()
                .2,
            hot.journal.events.as_slice()
        );
        control.with_io(|_, _, _, ctx| {
            let actual = frame.agents.read("new", ctx).unwrap().unwrap();
            assert_eq!(actual.position(), hot.state.agents["new"].state.pos);
            assert_eq!(actual.body_view(), &hot.state.agents["new"].state.body_view);
            assert_eq!(
                actual.body_state(),
                &hot.state.agents["new"].state.body_state
            );
            assert_eq!(actual.last_active(), hot.state.agents["new"].last_active);
        });
        let root = frame.prefix_state_root(8 << 20).unwrap();
        assert_eq!(&*root, &hot.current_state_root_hash().unwrap());
        count += 1;
    }
    assert_eq!(count, 9);
    assert!(hot.journal.events.iter().any(|event| matches!(
        event.body,
        crate::WorldEventBody::Domain(DomainEvent::BodyAttributesUpdated { .. })
    )));
    assert!(hot.journal.events.iter().any(|event| matches!(
        event.body,
        crate::WorldEventBody::Domain(DomainEvent::ActionAccepted { .. })
    )));
    assert!(!owner_world(&owner).state.agents.contains_key("new"));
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
fn foreign_or_wrong_identity_final_action_poison_before_any_accepted_or_result() {
    for wrong_id in [false, true] {
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let p = pages(&memory);
        let mut world = World::new();
        world
            .pending_actions
            .push_back(original(7, accepted_original()));
        let owner = owner(world, &p);
        let mut io = quota();
        let cancel: Box<dyn FnMut() -> bool> = Box::new(|| false);
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, cancel).unwrap();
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
        let frame = TickFrame::begin(&owner, &control).unwrap_or_else(|_| panic!("begin"));
        let front = frame.next_front(8 << 20).unwrap().unwrap();
        let foreign = MemoryBudget::new(32 << 20, 0).unwrap();
        let mut foreign_io = quota();
        let mut foreign_ctx =
            ControlPageContext::new(&foreign, &mut foreign_io, work(), 1_000_000, || false)
                .unwrap();
        let action = Action::RegisterAgent {
            agent_id: "new".into(),
            pos: GeoPos::new(0, 0, 0),
        };
        let final_action = if wrong_id {
            control
                .with_io(|_, _, _, ctx| ctx.clone_override_action_envelope(&action, 8, 8 << 20))
                .unwrap()
        } else {
            foreign_ctx
                .clone_override_action_envelope(&action, 7, 8 << 20)
                .unwrap()
        };
        assert!(
            frame
                .prepare_actor(&front, Some(&final_action), &[], 8 << 20)
                .is_err()
        );
        assert!(control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
        assert!(
            control
                .with_io(|tx, _, _, _| tx.contribute(|_| Ok::<(), PagedActionError>(())))
                .is_err()
        );
        assert!(frame.commands.stage.is_none());
        assert!(!owner_world(&owner).state.agents.contains_key("new"));
    }
}

#[test]
fn same_pool_and_action_id_cannot_rebind_an_actor_rejection() {
    use super::super::build_factory::tests::with_frame;

    const CAP: usize = 1 << 20;
    let mut world = World::new();
    world.submit_action(Action::MoveAgent {
        agent_id: "missing".into(),
        to: GeoPos::new(1, 2, 3),
    });
    with_frame(
        world,
        || false,
        |frame, memory| {
            let front = frame.next_front(CAP).unwrap().unwrap();
            let other = FrontData {
                original: memory
                    .reserve(1024, MemoryClass::Ordinary)
                    .unwrap()
                    .retain(original(front.original.id, accepted_original())),
            };
            let prepared = frame
                .prepare_actor(&front, None, &[], CAP)
                .unwrap()
                .unwrap();
            assert!(matches!(
                prepared.event(),
                DomainEvent::ActionRejected { action_id, .. } if *action_id == other.original.id
            ));
            assert!(matches!(
                frame.publish_actor_action(&other, prepared, CAP),
                Err(PagedActionError::Invalid("actor outcome source"))
            ));
            assert!(frame.commands.stage.is_none());
        },
    );
}

#[test]
fn actor_result_from_another_transaction_poisons_the_candidate() {
    use super::super::build_factory::tests::with_frame;
    use oasis7_formal_protocol::incremental_execution::ExecutionError;

    const CAP: usize = 1 << 20;
    let mut world = World::new();
    world.submit_action(Action::MoveAgent {
        agent_id: "missing".into(),
        to: GeoPos::new(1, 2, 3),
    });
    let other_world = world.clone();
    with_frame(
        world,
        || false,
        |source, _| {
            let front = source.next_front(CAP).unwrap().unwrap();
            let prepared = source
                .prepare_actor(&front, None, &[], CAP)
                .unwrap()
                .unwrap();
            with_frame(
                other_world,
                || false,
                |candidate, _| {
                    assert!(matches!(
                        candidate.publish_actor_action(&front, prepared, CAP),
                        Err(PagedActionError::Execution(ExecutionError::StaleGuard))
                    ));
                    assert!(candidate.commands.stage.is_none());
                    candidate.control.with_io(|tx, _, _, ctx| {
                        assert!(ctx.is_poisoned());
                        assert!(matches!(
                            tx.contribute(|_| Ok::<(), PagedActionError>(())),
                            Err(PagedActionError::Execution(ExecutionError::Aborted))
                        ));
                    });
                },
            );
        },
    );
}

const OBSERVATION_MAX: usize = 8 << 20;

fn observation_world() -> World {
    let mut world = World::new();
    world.module_registry = Default::default();
    world.state.module_instances.clear();
    world.state.installed_module_targets.clear();
    world.state.agents.insert(
        "actor".into(),
        AgentCell::new(AgentState::new("actor", GeoPos::new(0, 0, 0)), 0),
    );
    world.state.materials.insert("legacy-ore".into(), 3);
    world.state.material_ledgers.clear();
    world
}

fn observation_action(recipient: &str, time: u64) -> Action {
    use oasis7_agent_api::world_action::{Observation, ObservedAgent};

    Action::EmitObservation {
        observation: Observation {
            time,
            agent_id: recipient.into(),
            pos: GeoPos::new(15, 2, 3),
            visibility_range_cm: 140,
            visible_agents: vec![ObservedAgent {
                agent_id: "observed".into(),
                pos: GeoPos::new(16, 2, 3),
                distance_cm: 1,
            }],
        },
    }
}

fn observation_worker(
    cancelled: &std::sync::atomic::AtomicBool,
) -> crate::world::capability_authorization_command_stage::RawCommandWorker<'_> {
    use crate::world::capability_authorization_command_stage::RawCommandWorker;
    use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};

    RawCommandWorker {
        executable: WorkerExecutableV1::FixturePath(std::path::Path::new(
            "no-observation-rule-module",
        )),
        limits: WorkerLimitsV1 {
            address_space_bytes: OBSERVATION_MAX as u64,
            max_request_bytes: OBSERVATION_MAX as u64,
            max_output_bytes: OBSERVATION_MAX as u64,
            wall_time_ms: 1000,
        },
        cancelled,
        maximum_owned: OBSERVATION_MAX,
    }
}

#[test]
fn paid_observation_fifo_matches_hot_native_fallback_and_original_mailbox_routes() {
    use super::super::{build_factory::tests::with_frame, rule_frame::TickRulePrefix};
    use crate::WorldEventBody;
    use oasis7_agent_api::world_action::MaterialLedgerId;

    let mut source = observation_world();
    let query = || Action::QueryObservation {
        agent_id: "late".into(),
    };
    let body = || Action::BodyAction {
        agent_id: "late".into(),
        kind: "sense".into(),
        payload: serde_json::json!({"mode": "test"}),
    };
    let ids = [
        observation_action("actor", 0),
        query(),
        body(),
        Action::RegisterAgent {
            agent_id: "late".into(),
            pos: GeoPos::new(1, 2, 3),
        },
        query(),
        body(),
        observation_action("late", 1),
        observation_action("absent", 2),
    ]
    .map(|action| source.submit_action(action));
    let mut hot = source.clone();
    hot.step().unwrap();
    let hot_results = hot
        .journal
        .events
        .iter()
        .filter(|event| {
            matches!(
                &event.caused_by,
                Some(CausedBy::Action(id)) if ids.contains(id)
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(hot_results.len(), ids.len());
    for (index, event) in hot_results.iter().enumerate() {
        match (index, &event.body) {
            (
                1 | 2,
                WorldEventBody::Domain(DomainEvent::ActionRejected {
                    reason: RejectReason::AgentNotFound { agent_id },
                    ..
                }),
            ) => assert_eq!(agent_id, "late"),
            (
                4 | 5,
                WorldEventBody::Domain(DomainEvent::ActionRejected {
                    reason: RejectReason::RuleDenied { notes },
                    ..
                }),
            ) => assert_eq!(
                notes,
                &[if index == 4 {
                    "observation requires rule module"
                } else {
                    "body action requires body module"
                }]
            ),
            (0 | 6 | 7, WorldEventBody::Domain(DomainEvent::Observation { observation })) => {
                assert_eq!(observation.visible_agents[0].agent_id, "observed");
            }
            (3, WorldEventBody::Domain(DomainEvent::AgentRegistered { agent_id, .. })) => {
                assert_eq!(agent_id, "late");
            }
            _ => panic!("unexpected native result at {index}: {event:?}"),
        }
    }

    let treasury = source.state.resources.clone();
    let cancelled = std::sync::atomic::AtomicBool::new(false);
    let mut worker = observation_worker(&cancelled);
    with_frame(
        source,
        || false,
        |frame, _| {
            let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
            let prefix = || TickRulePrefix {
                treasury: &treasury,
                read_reducer_state: &no_reducer,
            };
            for (index, (id, expected)) in ids.into_iter().zip(hot_results).enumerate() {
                let front = frame
                    .next_governance_front(OBSERVATION_MAX, OBSERVATION_MAX)
                    .unwrap()
                    .unwrap();
                assert_eq!(front.original.id, id);
                let settled = frame
                    .run_and_settle_front_rule(&front, prefix(), &mut worker, &[], OBSERVATION_MAX)
                    .unwrap_or_else(|_| panic!("native observation Rule admission"));
                let mut settled = Some(settled);
                let mut published = frame
                    .dispatch_settled_action(&front, &mut settled, OBSERVATION_MAX)
                    .unwrap()
                    .expect("native actor result");
                assert!(settled.is_none());
                let result = published.result();
                assert_eq!(result.id, expected.id);
                let events = frame
                    .commands
                    .stage
                    .as_ref()
                    .unwrap()
                    .indexed_lifecycle_fields_for_test()
                    .2;
                assert_eq!(&events[result.index], expected);
                if index == 0 {
                    frame
                        .contribute(|ctx| {
                            let (compatibility, world) = frame
                                .materials
                                .projection(ctx)?
                                .expect("first Observation normalized the legacy materials");
                            assert_eq!(compatibility, &hot.state.materials);
                            assert_eq!(
                                Some(world),
                                hot.state.material_ledgers.get(&MaterialLedgerId::World)
                            );
                            Ok(())
                        })
                        .unwrap();
                }
                assert_eq!(
                    frame
                        .run_settled_pre_post_events(
                            &front,
                            &mut published,
                            prefix(),
                            &mut worker,
                            OBSERVATION_MAX,
                        )
                        .unwrap_or_else(|_| panic!("native observation PostEvent")),
                    0,
                );
                assert_eq!(
                    frame
                        .run_settled_post_action(
                            &front,
                            published,
                            prefix(),
                            &mut worker,
                            OBSERVATION_MAX
                        )
                        .unwrap_or_else(|_| panic!("native observation PostAction")),
                    0,
                );
            }
            assert!(
                frame
                    .next_governance_front(OBSERVATION_MAX, OBSERVATION_MAX)
                    .unwrap()
                    .is_none()
            );
            frame
                .contribute(|ctx| {
                    for id in ["actor", "late"] {
                        let actual = frame.agents.read(id, ctx)?.unwrap();
                        let expected = &hot.state.agents[id];
                        assert_eq!(actual.position(), expected.state.pos);
                        assert_eq!(actual.last_active(), expected.last_active);
                        assert_eq!(actual.body_view(), &expected.state.body_view);
                        assert_eq!(actual.mailbox().len(ctx)?, expected.mailbox.len());
                        assert!(expected.mailbox.iter().any(|event| matches!(
                    event, DomainEvent::Observation { observation } if observation.agent_id == id
                )));
                        for (index, event) in expected.mailbox.iter().enumerate() {
                            assert_eq!(actual.mailbox().get(index, ctx)?, Some(event));
                        }
                    }
                    assert!(frame.agents.read("absent", ctx)?.is_none());
                    assert!(!hot.state.agents.contains_key("absent"));
                    assert_eq!(frame.agents.read("actor", ctx)?.unwrap().last_active(), 0);
                    Ok(())
                })
                .unwrap();
        },
    );
}

#[test]
fn rewritten_observation_retains_same_batch_original_accepted_and_post_action_result() {
    use super::super::{build_factory::tests::with_frame, rule_frame::TickRulePrefix};
    use crate::WorldEventBody;

    let mut source = observation_world();
    source.submit_action(Action::RegisterAgent {
        agent_id: "late".into(),
        pos: GeoPos::new(1, 2, 3),
    });
    source.submit_action(accepted_original());
    source.submit_action(Action::QueryObservation {
        agent_id: "late".into(),
    });
    let mut hot = source.clone();
    let treasury = source.state.resources.clone();
    let replacement = observation_action("late", 17);
    let cancelled = std::sync::atomic::AtomicBool::new(false);
    let mut worker = observation_worker(&cancelled);
    with_frame(
        source,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
            let prefix = || TickRulePrefix {
                treasury: &treasury,
                read_reducer_state: &no_reducer,
            };
            for (rewritten, expect_accepted) in [(false, false), (true, true), (true, false)] {
                let front = frame
                    .next_governance_front(OBSERVATION_MAX, OBSERVATION_MAX)
                    .unwrap()
                    .unwrap();
                let original = hot.pop_control_action_hot().unwrap();
                assert_eq!(&*front.original, &original);
                hot.validate_governance_action_authorization(&original)
                    .unwrap();
                let (settled, native_input) = if rewritten {
                    let settled = frame
                        .settle_rule_override_for_test(
                            &front,
                            replacement.clone(),
                            &treasury,
                            OBSERVATION_MAX,
                        )
                        .unwrap();
                    hot.record_action_override(
                        crate::ActionOverrideRecord {
                            action_id: original.id,
                            original_action: original.action.clone(),
                            override_action: replacement.clone(),
                        },
                        Some(CausedBy::Action(original.id)),
                    )
                    .unwrap();
                    (settled, self::original(original.id, replacement.clone()))
                } else {
                    let settled = frame
                        .run_and_settle_front_rule(
                            &front,
                            prefix(),
                            &mut worker,
                            &[],
                            OBSERVATION_MAX,
                        )
                        .unwrap_or_else(|_| panic!("native registration Rule admission"));
                    (settled, original.clone())
                };
                assert_eq!(
                    frame.admitted_rule_action(&front, &settled).unwrap(),
                    &native_input
                );
                let expected = hot.action_to_event(&native_input).unwrap();
                hot.preflight_domain_event(&expected).unwrap();
                hot.append_action_accepted_event(&original).unwrap();
                let expected_index = hot.journal.events.len();
                let expected_id = hot
                    .append_event(expected, Some(CausedBy::Action(original.id)))
                    .unwrap();
                let mut published = frame
                    .dispatch_settled_action(&front, &mut Some(settled), OBSERVATION_MAX)
                    .unwrap()
                    .unwrap();
                assert_eq!(published.result().id, expected_id);
                assert_eq!(published.result().index, expected_index);
                assert_eq!(published.has_replacement(), rewritten);
                let events = frame
                    .commands
                    .stage
                    .as_ref()
                    .unwrap()
                    .indexed_lifecycle_fields_for_test()
                    .2;
                assert_eq!(events, hot.journal.events.as_slice());
                if expect_accepted {
                    assert!(matches!(
                        &events[expected_index - 1].body,
                        WorldEventBody::Domain(DomainEvent::ActionAccepted { action_id, action_kind, .. })
                            if *action_id == original.id
                                && action_kind == crate::world::module_runtime_labels::action_kind_label(&original.action)
                    ));
                }
                if rewritten {
                    assert!(matches!(
                        &events[expected_index].body,
                        WorldEventBody::Domain(DomainEvent::Observation { observation })
                            if observation.agent_id == "late" && observation.time == 17
                    ));
                }
                assert_eq!(
                    frame
                        .run_settled_pre_post_events(
                            &front,
                            &mut published,
                            prefix(),
                            &mut worker,
                            OBSERVATION_MAX,
                        )
                        .unwrap_or_else(|_| panic!("selected observation PostEvent")),
                    0,
                );
                assert_eq!(
                    frame
                        .run_settled_post_action(
                            &front,
                            published,
                            prefix(),
                            &mut worker,
                            OBSERVATION_MAX,
                        )
                        .unwrap_or_else(|_| panic!("selected observation PostAction")),
                    0,
                );
            }
            assert!(
                frame
                    .next_governance_front(OBSERVATION_MAX, OBSERVATION_MAX)
                    .unwrap()
                    .is_none()
            );
            assert_eq!(
                &*frame.prefix_state_root(OBSERVATION_MAX).unwrap(),
                &hot.current_state_root_hash().unwrap()
            );
        },
    );
}

#[test]
fn selected_observation_budget_and_cancellation_preserve_owner_and_original_fifo() {
    use super::super::{
        build_factory::tests::{POOL_SIZE, with_frame_owner, with_live_owner_frame},
        rule_frame::TickRulePrefix,
    };
    use oasis7_formal_protocol::incremental_execution::ExecutionError;
    use oasis7_formal_protocol::incremental_value::ValueTreeError;
    use oasis7_world_state::control_page_cbor::ControlPageError;
    use std::cell::Cell;

    for cancel in [false, true] {
        let mut source = observation_world();
        let action = observation_action("actor", 11);
        let action_id = source.submit_action(action.clone());
        let treasury = source.state.resources.clone();
        let original_state = source.current_state_root_hash().unwrap();
        let original_journal = source.journal.events.clone();
        let cancelled = Cell::new(false);
        let worker_cancelled = std::sync::atomic::AtomicBool::new(false);
        let mut worker = observation_worker(&worker_cancelled);
        let (owner, roots) = with_frame_owner(
            source,
            || cancelled.get(),
            |frame, memory| {
                let front = frame
                    .next_governance_front(OBSERVATION_MAX, OBSERVATION_MAX)
                    .unwrap()
                    .unwrap();
                let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
                let settled = frame
                    .run_and_settle_front_rule(
                        &front,
                        TickRulePrefix {
                            treasury: &treasury,
                            read_reducer_state: &no_reducer,
                        },
                        &mut worker,
                        &[],
                        OBSERVATION_MAX,
                    )
                    .unwrap_or_else(|_| panic!("Rule admission before the fault"));
                let stage = frame.commands.stage.as_ref().unwrap();
                let event_count = stage.private_event_count();
                let roots = (***frame.stage_s1_parent_roots).clone();
                let _filler = (!cancel).then(|| {
                    memory
                        .reserve(POOL_SIZE - memory.used(), MemoryClass::Ordinary)
                        .unwrap()
                });
                cancelled.set(cancel);
                let error = match frame.dispatch_settled_action(
                    &front,
                    &mut Some(settled),
                    OBSERVATION_MAX,
                ) {
                    Err(error) => error,
                    Ok(_) => panic!("fault must reject the selected Observation"),
                };
                if cancel {
                    assert!(matches!(
                        error,
                        PagedActionError::Page(ControlPageError::Value(ValueTreeError::Cancelled))
                    ));
                } else {
                    assert!(matches!(
                        error,
                        PagedActionError::Execution(ExecutionError::Memory(_))
                    ));
                }
                assert_eq!(
                    frame.commands.stage.as_ref().unwrap().private_event_count(),
                    event_count
                );
                frame.control.with_io(|tx, _, _, ctx| {
                    assert!(ctx.is_poisoned());
                    assert!(matches!(
                        tx.contribute(|_| Ok::<(), PagedActionError>(())),
                        Err(PagedActionError::Execution(ExecutionError::Aborted))
                    ));
                });
                roots
            },
        );
        assert_eq!(owner.roots(), &roots);
        let base = owner_world(&owner);
        assert_eq!(base.current_state_root_hash().unwrap(), original_state);
        assert_eq!(base.journal.events, original_journal);
        assert!(base.state.agents["actor"].mailbox.is_empty());
        with_live_owner_frame(
            owner,
            || false,
            |frame, _| {
                let front = frame
                    .next_governance_front(OBSERVATION_MAX, OBSERVATION_MAX)
                    .unwrap()
                    .unwrap();
                assert_eq!(front.original.id, action_id);
                assert_eq!(front.original.action, action);
            },
        );
    }
}

// #9193 E1d: paired direct TickFrame compile measurement.
