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
