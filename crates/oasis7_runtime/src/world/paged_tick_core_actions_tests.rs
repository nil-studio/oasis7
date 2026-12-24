//! Paid body DATA only: no preflight/publication/Accepted/Ready is certified.
use super::*;
use crate::agent_state::AgentState;
use crate::world::World;
use crate::world::capability_authorization_command_stage::IndexedCommandControl;
use crate::world::paged_actions::{
    PagedActionWorld,
    tests::{Pages, bootstrap, limits, pages, parent, quota, work},
};
use crate::{AgentCell, CausedBy, WorldEventBody};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_formal_protocol::incremental_execution::{
    ExecutionError, ExecutionTransaction, RootSetV1,
};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::agent_state::{CargoEntityEntry, CargoEntityKind};
use oasis7_world_state::control_page_cbor::TickEventMeta;
use std::mem::size_of;
use std::sync::Arc;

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

fn expected_domain_body_bytes(event: &DomainEvent) -> usize {
    let dynamic = match event {
        DomainEvent::AgentRegistered { agent_id, .. }
        | DomainEvent::AgentMoved { agent_id, .. } => agent_id.len(),
        DomainEvent::ActionRejected { reason, .. } => match reason {
            RejectReason::AgentAlreadyExists { agent_id }
            | RejectReason::AgentNotFound { agent_id } => agent_id.len(),
            RejectReason::RuleDenied { notes } => {
                notes.len() * size_of::<String>() + notes.iter().map(String::len).sum::<usize>()
            }
            _ => panic!("unexpected CoreActor rejection"),
        },
        _ => panic!("unexpected CoreActor event"),
    };
    size_of::<DomainEvent>() + dynamic
}

fn expected_reason_bytes(reason: &RejectReason) -> usize {
    let dynamic = match reason {
        RejectReason::AgentAlreadyExists { agent_id }
        | RejectReason::AgentNotFound { agent_id } => agent_id.len(),
        RejectReason::RuleDenied { notes } => {
            notes.capacity() * size_of::<String>() + notes.iter().map(String::len).sum::<usize>()
        }
        _ => panic!("unexpected temporary CoreActor reason"),
    };
    size_of::<RejectReason>() + dynamic
}

#[test]
fn paid_clock_requires_the_world_time_in_the_fenced_parent_and_saturates() {
    let mut base_world = World::new();
    base_world.state.time = u64::MAX;
    for simulation_tick in [u64::MAX, u64::MAX - 1] {
        let world = base_world.clone();
        let mut root = RootSetV1::empty("actor-clock".into(), [9; 32]).unwrap();
        root.simulation_tick = simulation_tick; // Host height remains zero.
        let memory = MemoryBudget::new(128 << 20, 0).unwrap();
        let pages = pages(&memory);
        let mut quota = quota();
        let cancel: Box<dyn FnMut() -> bool> = Box::new(|| false);
        let mut ctx =
            ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, cancel).unwrap();
        let mut sink = pages.clone();
        let owner = PagedActionWorld::bootstrap(
            Box::new(world),
            &root,
            Arc::new(pages.clone()),
            &mut sink,
            &mut ctx,
        )
        .map_err(|(_, error)| error)
        .unwrap();
        let owner = owner
            .bootstrap_effects(&mut sink, &mut ctx)
            .map_err(|(_, error)| error)
            .unwrap();
        let mut tx = ExecutionTransaction::begin(
            parent(owner.roots().clone()),
            [8; 32],
            &pages,
            &memory,
            limits(),
        )
        .unwrap();
        let control =
            IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 8 << 20)
                .unwrap();
        let prepared = TickFrame::begin(&owner, &control);
        if simulation_tick == u64::MAX {
            assert_eq!(prepared.unwrap().clock.time(), u64::MAX);
        } else {
            assert!(matches!(
                prepared,
                Err(PagedActionError::Invalid("tick parent/clock/pool"))
            ));
        }
        assert_eq!(owner.state().world.state.time, u64::MAX);
    }
}

#[test]
fn indexed_actor_bodies_share_latest_position_body_and_mailbox_without_install() {
    let mut world = existing();
    let actor = world.state.agents.get_mut("actor").unwrap();
    actor.state.body_view = oasis7_agent_api::world_action::BodyKernelView {
        mass_kg: 100,
        radius_cm: 20,
        thrust_limit: 100,
        cross_section_cm2: 50,
    };
    actor.state.body_state.cargo_entries.push(CargoEntityEntry {
        entity_id: "interface".into(),
        entity_kind: CargoEntityKind::InterfaceModuleItem,
        quantity: 1,
        size_per_unit: 1,
    });
    let base_slots = actor.state.body_state.slot_capacity;
    let mut view = actor.state.body_view.clone();
    view.mass_kg += 1;
    let position = GeoPos::new(5, 6, 7);
    let moved = Action::MoveAgent {
        agent_id: "actor".into(),
        to: position,
    };
    let expand = Action::ExpandBodyInterface {
        agent_id: "actor".into(),
        interface_module_item_id: "interface".into(),
    };
    world.pending_actions.extend(
        [
            moved.clone(),
            moved,
            expand.clone(),
            expand,
            Action::MoveAgent {
                agent_id: "actor".into(),
                to: GeoPos::new(8, 9, 10),
            },
        ]
        .into_iter()
        .zip(1..)
        .map(|(action, id)| ActionEnvelope {
            id,
            ..envelope(action)
        }),
    );
    world.next_action_id = 6;
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let pages = pages(&memory);
    let owner = owner(world, &pages);
    let mut quota = quota();
    let cancel: Box<dyn FnMut() -> bool> = Box::new(|| false);
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, cancel).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &pages,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = pages.clone();
    let control =
        IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 8 << 20).unwrap();
    let mut frame = TickFrame::begin(&owner, &control).unwrap();
    let maximum = 8 << 20;
    for ordinal in 1..=5 {
        let original = frame.next_front(maximum).unwrap().unwrap();
        assert_eq!(original.original.id, ordinal);
        let rewritten = (ordinal == 2).then(|| {
            control.with_io(|_, _, _, ctx| {
                ctx.clone_override_action_envelope(
                    &Action::EmitBodyAttributes {
                        agent_id: "actor".into(),
                        view: view.clone(),
                        reason: "paid test".into(),
                    },
                    original.original.id,
                    maximum,
                )
                .unwrap()
            })
        });
        let body = frame
            .prepare_actor(&original, rewritten.as_ref(), &[], maximum)
            .unwrap()
            .unwrap();
        assert_eq!(body.action_id(), ordinal);
        match ordinal {
            1 => assert!(
                matches!(body.event(), DomainEvent::AgentMoved { to, .. } if *to == position)
            ),
            2 => assert!(
                matches!(body.event(), DomainEvent::BodyAttributesUpdated { view: actual, .. } if *actual == view)
            ),
            3 => assert!(
                matches!(body.event(), DomainEvent::BodyInterfaceExpanded { slot_capacity, .. } if *slot_capacity == base_slots + 1)
            ),
            4 => assert!(
                matches!(body.event(), DomainEvent::BodyInterfaceExpandRejected { reason, .. } if reason == "interface module item unavailable or depleted")
            ),
            5 => assert!(
                matches!(body.event(), DomainEvent::AgentMoved { from, .. } if *from == position)
            ),
            _ => unreachable!(),
        }
        frame.contribute_actor_fields(body, maximum).unwrap();
    }
    assert!(frame.next_front(maximum).unwrap().is_none());
    control.with_io(|_, _, _, ctx| {
        let resources = std::collections::BTreeMap::new();
        let projection = frame.agents.projection(&resources, None, ctx).unwrap();
        let [row] = projection.rows.as_slice() else {
            panic!("one latest Actor")
        };
        assert_eq!(row.pos, GeoPos::new(8, 9, 10));
        assert_eq!(row.body_view, &view);
        assert_eq!(row.body_state.slot_capacity, base_slots + 1);
        assert_eq!(row.last_active, frame.clock.time());
        assert_eq!(row.mailbox.len(), 64);
        assert_eq!(row.appended.0.len() + row.appended.1.len(), 5);
    });
    assert_eq!(owner.state().world.state.time, 0);
    assert_eq!(
        owner.state().world.state.agents["actor"].state.pos,
        GeoPos::new(1, 2, 3)
    );
    assert_eq!(
        owner.state().world.state.agents["actor"]
            .state
            .body_state
            .slot_capacity,
        base_slots
    );
}
#[test]
fn actual_latest_actor_body_data_matches_original_hot_without_publishing_or_cloning_cell() {
    let base_world = existing();
    for case in 0..7 {
        let mut world = base_world.clone();
        if case == 6 {
            world.state.agents.insert(
                "industrial:actor".into(),
                AgentCell::new(AgentState::new("industrial:actor", GeoPos::new(0, 0, 0)), 0),
            );
        }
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
            5 | 6 => Action::RegisterAgent {
                agent_id: "industrial:actor".into(),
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
        let frame = TickFrame::begin(&owner, &control).unwrap_or_else(|_| panic!("begin frame"));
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
        let body_bytes = expected_domain_body_bytes(&expected);
        assert_eq!(memory.used(), before + body_bytes);
        assert_eq!(
            owner.state().world.state.agents["actor"].state.pos,
            GeoPos::new(1, 2, 3)
        );
        assert_eq!(owner.state().world.state.agents["actor"].mailbox.len(), 64);
        assert!(!owner.state().world.state.agents.contains_key("new"));
        control.with_io(|tx, source, _, ctx| {
            assert_eq!(
                oasis7_world_state::control_page_cbor::read_effect_owner_metadata(tx, source, ctx)
                    .unwrap(),
                owner.state().effects.unwrap(),
            );
        });
        drop(source);
        drop(frame);
        drop(control);
        drop(ctx);
        drop(tx);
        drop(owner);
        drop(sink);
        drop(p);
        assert_eq!(body.event(), &expected);
        assert_eq!(memory.used(), body_bytes);
        drop(body);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn core_actor_domain_owner_moves_into_one_paid_world_event() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let owner = owner(World::new(), &p);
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
    let frame = TickFrame::begin(&owner, &control).unwrap_or_else(|_| panic!("begin frame"));
    let source = envelope(Action::RegisterAgent {
        agent_id: "new-agent".into(),
        pos: GeoPos::new(2, 3, 4),
    });
    let body = frame
        .prepare_core_actor_body(&source, &[], 8 << 20)
        .unwrap()
        .unwrap();
    let cause = CausedBy::Action(source.id);
    let event = control.with_io(|_, _, _, ctx| {
        body.into_tick_event(
            TickEventMeta {
                id: 19,
                time: 23,
                caused_by: Some(&cause),
            },
            8 << 20,
            ctx,
        )
    });
    let event = event.unwrap();
    assert_eq!(
        event.value(),
        &crate::WorldEvent {
            id: 19,
            time: 23,
            caused_by: Some(cause),
            body: WorldEventBody::Domain(DomainEvent::AgentRegistered {
                registration_contract_version: 1,
                agent_id: "new-agent".into(),
                pos: GeoPos::new(2, 3, 4),
            }),
        }
    );
    let event_bytes = size_of::<crate::WorldEvent>() + "new-agent".len();
    assert!(event.uses_budget(&memory));

    control.with_io(|tx, source, _, ctx| {
        assert_eq!(
            oasis7_world_state::control_page_cbor::read_effect_owner_metadata(tx, source, ctx)
                .unwrap(),
            owner.state().effects.unwrap(),
        );
    });
    drop(source);
    drop(frame);
    drop(control);
    drop(ctx);
    drop(tx);
    drop(owner);
    drop(sink);
    drop(p);
    assert_eq!(memory.used(), event_bytes);
    drop(event);
    assert_eq!(memory.used(), 0);
}

#[test]
fn actor_body_reads_registration_movement_and_policy_from_real_latest_inputs() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let owner = owner(World::new(), &p);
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
        let body_n = expected_domain_body_bytes(&expected);
        let reason_n = match &expected {
            DomainEvent::ActionRejected { reason, .. } => expected_reason_bytes(reason),
            _ => 0,
        };
        for available in [0, body_n - 1, body_n] {
            let memory = MemoryBudget::new(1024 + reason_n + available, 0).unwrap();
            let mut io = quota();
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
            let before = memory.used();
            assert_eq!(before, 1024);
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
            if available < body_n {
                assert!(matches!(
                    result,
                    Err(PagedActionError::Execution(ExecutionError::Memory(_)))
                ));
                assert!(ctx.is_poisoned());
                assert_eq!(memory.used(), before);
            } else {
                let body = result.unwrap();
                assert_eq!(body.event(), &expected);
                assert_eq!(memory.used(), before + body_n);
                drop(body);
                assert_eq!(memory.used(), before);
            }
            drop(ctx);
            assert_eq!(memory.used(), 0);
        }
    }
}

#[test]
fn temporary_rejection_reason_and_destination_body_are_both_paid_until_source_drop() {
    for case in 0..3 {
        let id = "paid-agent-界";
        let to = GeoPos::new(4, 5, 6);
        let expected_reason = match case {
            0 => RejectReason::AgentAlreadyExists {
                agent_id: id.into(),
            },
            1 => RejectReason::AgentNotFound {
                agent_id: id.into(),
            },
            _ => RejectReason::RuleDenied {
                notes: vec![format!(
                    "move denied by gameplay forbidden_location_ids: {}:{}:{}",
                    to.x_cm, to.y_cm, to.z_cm
                )],
            },
        };
        let expected_body = DomainEvent::ActionRejected {
            action_id: 7,
            reason: expected_reason.clone(),
        };
        let reason_n = expected_reason_bytes(&expected_reason);
        let body_n = expected_domain_body_bytes(&expected_body);

        for available in [0, body_n - 1, body_n] {
            let memory = MemoryBudget::new(1024 + reason_n + available, 0).unwrap();
            let mut io = quota();
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
            let baseline = memory.used();
            let reason = match case {
                0 => agent_already_exists_reason(id, reason_n, &mut ctx),
                1 => agent_not_found_reason(id, reason_n, &mut ctx),
                _ => forbidden_reason(to, reason_n, &mut ctx),
            }
            .unwrap();
            assert_eq!(reason.value, expected_reason);
            assert_eq!(reason.fee.bytes(), reason_n);
            assert_eq!(memory.used(), baseline + reason_n);

            let result = action_rejected_body(7, &reason, body_n, &mut ctx);
            if available < body_n {
                assert!(matches!(
                    result,
                    Err(PagedActionError::Execution(ExecutionError::Memory(_)))
                ));
                assert!(ctx.is_poisoned());
                drop(reason);
                assert_eq!(memory.used(), baseline);
            } else {
                let body = result.unwrap();
                assert_eq!(body.event(), &expected_body);
                let peak = memory.used();
                assert_eq!(peak, baseline + reason_n + body_n);
                drop(reason);
                let retained = memory.used();
                assert_eq!(retained, baseline + body_n);
                assert!(
                    peak > retained,
                    "temporary source must overlap the destination"
                );
                drop(body);
                assert_eq!(memory.used(), baseline);
            }
            drop(ctx);
            assert_eq!(memory.used(), 0);
        }
    }
}

#[test]
fn temporary_reason_graph_reserves_zero_n_minus_one_and_exact_n() {
    let id = "paid-agent-界";
    let to = GeoPos::new(i64::MIN, i64::MAX, -1);
    let expected = [
        RejectReason::AgentAlreadyExists {
            agent_id: id.into(),
        },
        RejectReason::AgentNotFound {
            agent_id: id.into(),
        },
        RejectReason::RuleDenied {
            notes: vec![format!(
                "move denied by gameplay forbidden_location_ids: {}:{}:{}",
                to.x_cm, to.y_cm, to.z_cm
            )],
        },
    ];
    for (case, reason) in expected.into_iter().enumerate() {
        let n = expected_reason_bytes(&reason);
        for available in [0, n - 1, n] {
            let memory = MemoryBudget::new(1024 + available, 0).unwrap();
            let mut io = quota();
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
            let baseline = memory.used();
            let result = ctx.contribute(|ctx| match case {
                0 => agent_already_exists_reason(id, n, ctx),
                1 => agent_not_found_reason(id, n, ctx),
                _ => forbidden_reason(to, n, ctx),
            });
            if available < n {
                assert!(matches!(
                    result,
                    Err(PagedActionError::Execution(ExecutionError::Memory(_)))
                ));
                assert!(ctx.is_poisoned());
                assert_eq!(memory.used(), baseline);
            } else {
                let owner = result.unwrap();
                assert_eq!(owner.value, reason);
                assert_eq!(owner.fee.bytes(), n);
                assert_eq!(memory.used(), baseline + n);
                drop(owner);
                assert_eq!(memory.used(), baseline);
            }
            drop(ctx);
            assert_eq!(memory.used(), 0);
        }
    }
}
