//! Real Frame publication compared with the original Hot event reducer.
use super::*;
use crate::World;
use crate::agent_cell::AgentCell;
use crate::agent_state::AgentState;
use crate::world::capability_authorization_command_stage::IndexedCommandControl;
use crate::world::paged_actions::tests::{bootstrap, limits, pages, parent, quota, work};
use oasis7_agent_api::world_action::{BodyKernelView, GeoPos};
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::control_page_cbor::{ControlPageContext, DomainEventParts};
use std::collections::BTreeMap;

#[test]
fn actual_body_publication_preserves_latest_fields_mailbox_events_and_full_root() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let p = pages(&memory);
    let mut world = World::new();
    let mut cell = AgentCell::new(AgentState::new("body", GeoPos::new(1, 2, 3)), 1);
    cell.state.body_state.frame_kind = "nonempty original frame".repeat(8);
    world.state.agents.insert("body".into(), cell);
    world.state.materials = BTreeMap::from([("ore".into(), 3)]);
    world.state.material_ledgers.clear();
    let owner = bootstrap(world, &p);
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let owner = owner
        .bootstrap_effects(&mut p.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap();
    drop(ctx);
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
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
    let mut hot = owner.state().world.clone();
    hot.state.time = frame.clock.time();
    // Direct event DATA preserves the original reducer's lack of range guards.
    let first = BodyKernelView {
        mass_kg: 123,
        radius_cm: 0,
        thrust_limit: 8,
        cross_section_cm2: 9,
    };
    let second = BodyKernelView {
        mass_kg: 456,
        radius_cm: 0,
        thrust_limit: 18,
        cross_section_cm2: 19,
    };
    let events = [
        DomainEventParts::BodyAttributesUpdated {
            agent_id: "body",
            view: &first,
            reason: "first",
        },
        DomainEventParts::BodyAttributesRejected {
            agent_id: "body",
            reason: "guard failure",
        },
        DomainEventParts::BodyAttributesUpdated {
            agent_id: "body",
            view: &second,
            reason: "second",
        },
        DomainEventParts::BodyInterfaceExpandRejected {
            agent_id: "body",
            consumed_item_id: "item",
            reason: "missing slot",
        },
    ];
    for (index, parts) in events.into_iter().enumerate() {
        let body = control
            .with_io(|_, _, _, ctx| ctx.construct_tick_domain_event_body(parts, 8 << 20))
            .unwrap();
        let action_id = 100 + index as u64;
        let expected_id = hot
            .append_event(
                WorldEventBody::Domain(body.value().clone()),
                Some(crate::CausedBy::Action(action_id)),
            )
            .unwrap();
        assert_eq!(
            frame
                .publish_body_event_body(body, action_id, 8 << 20)
                .unwrap(),
            expected_id
        );
        control.with_io(|_, _, _, ctx| {
            let actual = frame.agents.read("body", ctx).unwrap().unwrap();
            assert_eq!(
                actual.body_view(),
                &hot.state.agents["body"].state.body_view
            );
            assert_eq!(
                actual.body_state(),
                &hot.state.agents["body"].state.body_state
            );
            assert_eq!(actual.last_active(), hot.state.agents["body"].last_active);
            assert_eq!(frame.materials.compatibility(), &hot.state.materials);
        });
        let root = super::super::state_root::prefix_state_root(
            &owner.state().world,
            frame.commands.stage.as_ref().unwrap(),
            super::super::state_root::TickRootRows {
                agents: &frame.agents,
                materials: &frame.materials,
                factories: &frame.factories,
                modules: &frame.modules,
                governance: &frame.governance,
                maximum_projection: 8 << 20,
            },
            frame.clock,
            &control,
        )
        .unwrap();
        assert_eq!(&*root, &hot.current_state_root_hash().unwrap());
        assert_eq!(
            frame
                .commands
                .stage
                .as_ref()
                .unwrap()
                .indexed_events_for_test(),
            hot.journal.events.as_slice()
        );
        assert!(owner.state().world.state.material_ledgers.is_empty());
        assert_ne!(
            owner.state().world.state.agents["body"].state.body_view,
            first
        );
    }
}

#[test]
fn missing_body_event_target_keeps_paid_original_error_and_restores_unpublished_stage() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let p = pages(&memory);
    let owner = bootstrap(World::new(), &p);
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let owner = owner
        .bootstrap_effects(&mut p.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap();
    drop(ctx);
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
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
    let next = frame
        .commands
        .stage
        .as_ref()
        .unwrap()
        .current_event_metadata(None)
        .id;
    let body = control
        .with_io(|_, _, _, ctx| {
            ctx.construct_tick_domain_event_body(
                DomainEventParts::BodyAttributesRejected {
                    agent_id: "missing",
                    reason: "guard",
                },
                8 << 20,
            )
        })
        .unwrap();
    let error = frame.publish_body_event_body(body, 1, 8 << 20).unwrap_err();
    let PagedActionError::Effects(failure) = &error else {
        panic!("funded original missing target error")
    };
    assert_eq!(
        failure.world_error(),
        Some(&crate::WorldError::AgentNotFound {
            agent_id: "missing".into(),
        })
    );
    let stage = frame.commands.stage.as_ref().expect("Stage restored");
    assert_eq!(stage.current_event_metadata(None).id, next);
    assert!(stage.indexed_events_for_test().is_empty());
    control.with_io(|tx, _, _, ctx| {
        assert!(ctx.is_poisoned());
        assert!(tx.contribute(|_| Ok::<_, PagedActionError>(())).is_err());
    });
    assert!(owner.state().world.state.agents.is_empty());
}

#[test]
fn real_body_action_producer_after_publication_uses_latest_view_for_next_guard() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let p = pages(&memory);
    let mut world = World::new();
    let mut state = AgentState::new("body", GeoPos::new(1, 2, 3));
    state.body_view = BodyKernelView {
        mass_kg: 100,
        radius_cm: 10,
        thrust_limit: 100,
        cross_section_cm2: 100,
    };
    world
        .state
        .agents
        .insert("body".into(), AgentCell::new(state, 1));
    let owner = bootstrap(world, &p);
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let owner = owner
        .bootstrap_effects(&mut p.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap();
    drop(ctx);
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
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
    let mut hot = owner.state().world.clone();
    hot.state.time = frame.clock.time();
    for (index, mass_kg) in [1000, 5000, 60000, 500].into_iter().enumerate() {
        let view = BodyKernelView {
            mass_kg,
            radius_cm: 10,
            thrust_limit: 100,
            cross_section_cm2: 100,
        };
        let action_id = 200 + index as u64;
        let envelope = crate::ActionEnvelope {
            id: action_id,
            action: crate::Action::EmitBodyAttributes {
                agent_id: "body".into(),
                view: view.clone(),
                reason: "real following action".into(),
            },
            governance_authorization: None,
            committed_recipe_origin: None,
        };
        let expected = hot.action_to_event(&envelope).unwrap();
        if index == 2 {
            assert!(matches!(
                &expected,
                WorldEventBody::Domain(DomainEvent::BodyAttributesRejected { .. })
            ));
        } else {
            assert!(matches!(
                &expected,
                WorldEventBody::Domain(DomainEvent::BodyAttributesUpdated { .. })
            ));
        }
        let actual = frame
            .prepare_body_attributes_event(
                action_id,
                "body",
                &view,
                "real following action",
                8 << 20,
            )
            .unwrap();
        assert_eq!(WorldEventBody::Domain(actual.value().clone()), expected);
        let expected_id = hot
            .append_event(expected, Some(crate::CausedBy::Action(action_id)))
            .unwrap();
        assert_eq!(
            frame
                .publish_body_event_body(actual, action_id, 8 << 20)
                .unwrap(),
            expected_id
        );
        let root = super::super::state_root::prefix_state_root(
            &owner.state().world,
            frame.commands.stage.as_ref().unwrap(),
            super::super::state_root::TickRootRows {
                agents: &frame.agents,
                materials: &frame.materials,
                factories: &frame.factories,
                modules: &frame.modules,
                governance: &frame.governance,
                maximum_projection: 8 << 20,
            },
            frame.clock,
            &control,
        )
        .unwrap();
        assert_eq!(&*root, &hot.current_state_root_hash().unwrap());
        assert_eq!(
            frame
                .commands
                .stage
                .as_ref()
                .unwrap()
                .indexed_events_for_test(),
            hot.journal.events.as_slice()
        );
    }
    assert_eq!(
        owner.state().world.state.agents["body"]
            .state
            .body_view
            .mass_kg,
        100
    );
}
