//! Real action production, publication and latest dynamic state against Hot.
use super::*;
use crate::agent_cell::AgentCell;
use crate::agent_state::AgentState;
use crate::world::World;
use crate::world::capability_authorization_command_stage::IndexedCommandControl;
use crate::world::paged_actions::tests::{bootstrap, limits, pages, parent, quota, work};
use crate::{Action, ActionEnvelope, DomainEvent, WorldEventBody};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::agent_state::{
    BodyModuleSlot, BodySlotType, CargoEntityEntry, CargoEntityKind,
};
use oasis7_world_state::control_page_cbor::ControlPageContext;
fn world(depleted_first: bool) -> World {
    let mut world = World::new();
    let mut state = AgentState::new("body", GeoPos::new(1, 2, 3));
    state.body_state.slots = ["slot-3", "slot-4"]
        .into_iter()
        .map(|id| BodyModuleSlot {
            slot_id: id.into(),
            slot_type: BodySlotType::Universal,
            installed_module: None,
            locked: false,
        })
        .collect();
    let item = CargoEntityEntry {
        entity_id: "item".into(),
        entity_kind: CargoEntityKind::InterfaceModuleItem,
        quantity: 2,
        size_per_unit: 4,
    };
    state.body_state.cargo_entries.push(item.clone());
    if depleted_first {
        let mut depleted = item;
        depleted.quantity = 0;
        state.body_state.cargo_entries.insert(0, depleted);
    }
    world
        .state
        .agents
        .insert("body".into(), AgentCell::new(state, 1));
    world
}
fn action(id: u64) -> ActionEnvelope {
    ActionEnvelope {
        id,
        action: Action::ExpandBodyInterface {
            agent_id: "body".into(),
            interface_module_item_id: " \u{2003}item\u{3000}".into(),
        },
        governance_authorization: None,
        committed_recipe_origin: None,
    }
}

#[test]
fn successive_real_expansions_and_depleted_rejection_match_hot_events_and_complete_root() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let p = pages(&memory);
    let owner = bootstrap(world(false), &p);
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
    for id in 1..=3 {
        let action = action(id);
        let expected = hot.action_to_event(&action).unwrap();
        if id == 3 {
            assert!(matches!(
                &expected,
                WorldEventBody::Domain(DomainEvent::BodyInterfaceExpandRejected { .. })
            ));
        } else {
            let expected_slot = if id == 1 { "slot-5" } else { "slot-6" };
            assert!(
                matches!(&expected, WorldEventBody::Domain(DomainEvent::BodyInterfaceExpanded { new_slot_id, .. }) if new_slot_id == expected_slot)
            );
        }
        let actual = frame
            .prepare_body_interface_expansion_event(id, "body", " \u{2003}item\u{3000}", 8 << 20)
            .unwrap();
        assert_eq!(WorldEventBody::Domain(actual.value().clone()), expected);
        let expected_id = hot
            .append_event(expected, Some(crate::CausedBy::Action(id)))
            .unwrap();
        assert_eq!(
            frame.publish_body_event_body(actual, id, 8 << 20).unwrap(),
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
        control.with_io(|_, _, _, ctx| {
            let current = frame.agents.read("body", ctx).unwrap().unwrap();
            assert_eq!(
                current.body_state(),
                &hot.state.agents["body"].state.body_state
            );
            assert_eq!(current.last_active(), hot.state.agents["body"].last_active);
        });
    }
    assert_eq!(
        owner.state().world.state.agents["body"]
            .state
            .body_state
            .cargo_entries[0]
            .quantity,
        2
    );
}

#[test]
fn eligibility_any_success_but_first_consumption_depleted_preserves_original_paid_fatal() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let p = pages(&memory);
    let owner = bootstrap(world(true), &p);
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
    let expected = hot.action_to_event(&action(1)).unwrap();
    assert!(matches!(
        &expected,
        WorldEventBody::Domain(DomainEvent::BodyInterfaceExpanded { .. })
    ));
    let original_error = hot
        .append_event(expected, Some(crate::CausedBy::Action(1)))
        .unwrap_err();
    let next = frame
        .commands
        .stage
        .as_ref()
        .unwrap()
        .current_event_metadata(None)
        .id;
    let body = frame
        .prepare_body_interface_expansion_event(1, "body", " \u{2003}item\u{3000}", 8 << 20)
        .unwrap();
    assert!(matches!(
        body.value(),
        DomainEvent::BodyInterfaceExpanded { .. }
    ));
    let error = frame.publish_body_event_body(body, 1, 8 << 20).unwrap_err();
    let PagedActionError::Effects(failure) = &error else {
        panic!("original funded reducer failure")
    };
    assert_eq!(failure.world_error(), Some(&original_error));
    let stage = frame.commands.stage.as_ref().expect("Stage restored");
    assert!(stage.indexed_events_for_test().is_empty());
    assert_eq!(stage.current_event_metadata(None).id, next);
    control.with_io(|tx, _, _, ctx| {
        assert!(ctx.is_poisoned());
        assert!(tx.contribute(|_| Ok::<_, PagedActionError>(())).is_err());
    });
    assert_eq!(
        owner.state().world.state.agents["body"]
            .state
            .body_state
            .cargo_entries[0]
            .quantity,
        0
    );
    drop(frame);
    drop(control);
    drop(ctx);
    drop(tx);
    drop(owner);
    drop(sink);
    drop(p);
    assert!(
        memory.used() > 0,
        "the original error owner still holds its graph"
    );
    drop(error);
    assert_eq!(memory.used(), 0);
}
