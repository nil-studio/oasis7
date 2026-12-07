//! Paid body DATA only: no preflight/publication/Accepted/Ready is certified.
use super::*;
use crate::agent_state::AgentState;
use crate::world::World;
use crate::world::capability_authorization_command_stage::IndexedCommandControl;
use crate::world::paged_actions::{
    PagedActionWorld,
    tests::{Pages, bootstrap, limits, pages, parent, quota, work},
};
use crate::{AgentCell, WorldEventBody};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_formal_protocol::incremental_execution::{ExecutionError, ExecutionTransaction};
use oasis7_proto::memory_budget::MemoryBudget;

fn envelope(action: Action) -> ActionEnvelope {
    ActionEnvelope {
        id: 7,
        action,
        governance_authorization: None,
        committed_recipe_origin: None,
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
fn existing() -> World {
    let mut world = World::new();
    let mut cell = AgentCell::new(AgentState::new("actor", GeoPos::new(1, 2, 3)), 0);
    // Persistent children must remain borrowed; the producer only needs pos.
    for _ in 0..64 {
        cell.mailbox.push_back(DomainEvent::AgentMoved {
            agent_id: "large-child".repeat(100),
            from: GeoPos::new(0, 0, 0),
            to: GeoPos::new(1, 0, 0),
        });
    }
    world.state.agents.insert("actor".into(), cell);
    world
}
#[test]
fn actual_latest_actor_body_data_matches_original_hot_without_publishing_or_cloning_cell() {
    for case in 0..5 {
        let mut world = existing();
        let target = GeoPos::new(9, 8, 7);
        if case == 4 {
            world.state.gameplay_policy.forbidden_location_ids = vec!["9:8:7".into()];
        }
        let action = match case {
            0 => Action::RegisterAgent {
                agent_id: "actor".into(),
                pos: target,
            },
            1 => Action::RegisterAgent {
                agent_id: "new".into(),
                pos: target,
            },
            2 => Action::MoveAgent {
                agent_id: "missing".into(),
                to: target,
            },
            _ => Action::MoveAgent {
                agent_id: "actor".into(),
                to: target,
            },
        };
        let source = envelope(action);
        let WorldEventBody::Domain(expected) = world.action_to_event(&source).unwrap() else {
            panic!("core body oracle");
        };
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let p = pages(&memory);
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
        let mut frame =
            TickFrame::begin(&owner, &control).unwrap_or_else(|_| panic!("begin frame"));
        let before = memory.used();
        let body = frame
            .prepare_core_actor_body(
                &source,
                &owner
                    .state()
                    .world
                    .state
                    .gameplay_policy
                    .forbidden_location_ids,
                8 << 20,
            )
            .unwrap()
            .unwrap();
        assert_eq!(body.event(), &expected);
        assert!(body.uses_budget(&memory));
        assert_eq!(memory.used(), before + body.fee.bytes());
        assert_eq!(
            owner.state().world.state.agents["actor"].state.pos,
            GeoPos::new(1, 2, 3)
        );
        assert_eq!(owner.state().world.state.agents["actor"].mailbox.len(), 64);
        assert!(!owner.state().world.state.agents.contains_key("new"));
        let stage = frame.commands.stage.take().unwrap();
        let parts = stage.into_indexed_parts().unwrap();
        assert!(
            parts.events.is_empty(),
            "body construction published an event or Accepted"
        );
        drop(parts);
        drop(source);
        drop(frame);
        drop(control);
        drop(ctx);
        drop(tx);
        drop(owner);
        drop(sink);
        drop(p);
        assert_eq!(body.event(), &expected);
        assert_eq!(memory.used(), body.fee.bytes());
        drop(body);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn actor_body_reads_registration_movement_and_policy_from_real_latest_inputs() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let owner = owner(World::new(), &p);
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
    let mut frame = TickFrame::begin(&owner, &control).unwrap_or_else(|_| panic!("begin frame"));
    // These are existing actual field DATA ports, not a claim that these
    // actions were selected, accepted or published by the complete tick.
    frame
        .contribute_registration("new", GeoPos::new(2, 0, 0), 8 << 20)
        .unwrap();
    frame
        .contribute_movement("new", GeoPos::new(3, 0, 0))
        .unwrap();
    let duplicate = frame
        .prepare_core_actor_body(
            &envelope(Action::RegisterAgent {
                agent_id: "new".into(),
                pos: GeoPos::new(9, 0, 0),
            }),
            &[],
            8 << 20,
        )
        .unwrap()
        .unwrap();
    assert!(
        matches!(duplicate.event(),DomainEvent::ActionRejected {reason:RejectReason::AgentAlreadyExists {agent_id},..} if agent_id=="new")
    );
    let source = envelope(Action::MoveAgent {
        agent_id: "new".into(),
        to: GeoPos::new(4, 0, 0),
    });
    let moved = frame
        .prepare_core_actor_body(&source, &[], 8 << 20)
        .unwrap()
        .unwrap();
    assert!(
        matches!(moved.event(),DomainEvent::AgentMoved {from,to,..} if *from==GeoPos::new(3,0,0)&&*to==GeoPos::new(4,0,0))
    );
    let latest = vec!["4:0:0".into()];
    assert!(
        owner
            .state()
            .world
            .state
            .gameplay_policy
            .forbidden_location_ids
            .is_empty()
    );
    let forbidden = frame
        .prepare_core_actor_body(&source, &latest, 8 << 20)
        .unwrap()
        .unwrap();
    assert!(
        matches!(forbidden.event(),DomainEvent::ActionRejected {reason:RejectReason::RuleDenied {notes},..} if notes==&["move denied by gameplay forbidden_location_ids: 4:0:0"])
    );
    drop(duplicate);
    drop(moved);
    drop(forbidden);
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
fn body_and_reason_graphs_reserve_before_construction_at_zero_n_minus_one_and_n() {
    for case in 0..5 {
        let id = "paid-agent-界";
        let to = GeoPos::new(i64::MIN, i64::MAX, -1);
        let expected = match case {
            0 => DomainEvent::AgentRegistered {
                registration_contract_version: 1,
                agent_id: id.into(),
                pos: to,
            },
            1 => DomainEvent::ActionRejected {
                action_id: 7,
                reason: RejectReason::AgentAlreadyExists {
                    agent_id: id.into(),
                },
            },
            2 => DomainEvent::ActionRejected {
                action_id: 7,
                reason: RejectReason::AgentNotFound {
                    agent_id: id.into(),
                },
            },
            3 => DomainEvent::AgentMoved {
                agent_id: id.into(),
                from: GeoPos::new(1, 2, 3),
                to,
            },
            _ => DomainEvent::ActionRejected {
                action_id: 7,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "move denied by gameplay forbidden_location_ids: {}:{}:{}",
                        to.x_cm, to.y_cm, to.z_cm
                    )],
                },
            },
        };
        let n = size_of::<DomainEvent>()
            + if let DomainEvent::ActionRejected {
                reason: RejectReason::RuleDenied { notes },
                ..
            } = &expected
            {
                size_of::<String>() + notes[0].len()
            } else {
                id.len()
            };
        for available in [0, n - 1, n] {
            const LIMIT: usize = 1 << 20;
            let memory = MemoryBudget::new(LIMIT, 0).unwrap();
            let mut io = quota();
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
            let filler = memory
                .reserve(LIMIT - memory.used() - available, MemoryClass::Ordinary)
                .unwrap();
            let before = memory.used();
            let result = ctx.contribute(|ctx| match case {
                0 => registration_body(7, id, to, registration_plan(false), 1 << 19, ctx),
                1 => registration_body(7, id, to, registration_plan(true), 1 << 19, ctx),
                2 => movement_body(7, id, to, MovementPlan::MissingAgent, 1 << 19, ctx),
                3 => movement_body(
                    7,
                    id,
                    to,
                    MovementPlan::Move {
                        from: GeoPos::new(1, 2, 3),
                        to,
                    },
                    1 << 19,
                    ctx,
                ),
                _ => movement_body(7, id, to, MovementPlan::Forbidden, 1 << 19, ctx),
            });
            if available < n {
                assert!(matches!(
                    result,
                    Err(PagedActionError::Execution(ExecutionError::Memory(_)))
                ));
                assert!(ctx.is_poisoned());
                assert_eq!(memory.used(), before);
            } else {
                let body = result.unwrap();
                assert_eq!(body.event(), &expected);
                assert_eq!(memory.used(), before + n);
                drop(body);
                assert_eq!(memory.used(), before);
            }
            drop(filler);
            drop(ctx);
            assert_eq!(memory.used(), 0);
        }
    }
}
