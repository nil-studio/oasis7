//! Original Hot action oracle for the real paid expansion DATA producer.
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
use oasis7_world_state::agent_state::{BodyModuleSlot, CargoEntityEntry, CargoEntityKind};

fn world() -> World {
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
    state.body_state.cargo_entries = vec![CargoEntityEntry {
        entity_id: "item".into(),
        entity_kind: CargoEntityKind::InterfaceModuleItem,
        quantity: 1,
        size_per_unit: 4,
    }];
    world
        .state
        .agents
        .insert("body".into(), AgentCell::new(state, 1));
    world
}
fn hot(world: &World, item: &str) -> DomainEvent {
    let envelope = ActionEnvelope {
        id: 1,
        action: Action::ExpandBodyInterface {
            agent_id: "body".into(),
            interface_module_item_id: item.into(),
        },
        governance_authorization: None,
        committed_recipe_origin: None,
    };
    match world.action_to_event(&envelope).unwrap() {
        WorldEventBody::Domain(event) => event,
        _ => panic!("original expansion domain"),
    }
}

#[test]
fn expansion_data_matches_actual_hot_missing_trim_guards_duplicates_and_slot_collisions() {
    for case in 0..7 {
        let mut world = world();
        let item = match case {
            1 => " \u{2003} ",
            2 => " \u{2003}item\u{3000}",
            _ => "item",
        };
        match case {
            0 => world.state.agents.clear(),
            3 => {
                world
                    .state
                    .agents
                    .get_mut("body")
                    .unwrap()
                    .state
                    .body_state
                    .slot_capacity = 128
            }
            4 => world
                .state
                .agents
                .get_mut("body")
                .unwrap()
                .state
                .body_state
                .cargo_entries
                .clear(),
            5 => {
                let state = &mut world.state.agents.get_mut("body").unwrap().state.body_state;
                let mut depleted = state.cargo_entries[0].clone();
                depleted.quantity = 0;
                state.cargo_entries.insert(0, depleted);
            }
            6 => {
                world
                    .state
                    .agents
                    .get_mut("body")
                    .unwrap()
                    .state
                    .body_state
                    .expansion_level = u16::MAX
            }
            _ => {}
        }
        let expected = hot(&world, item);
        if case == 2 || case == 5 || case == 6 {
            assert!(
                matches!(&expected, DomainEvent::BodyInterfaceExpanded { new_slot_id, .. } if new_slot_id == "slot-5")
            );
        }
        let memory = MemoryBudget::new(128 << 20, 0).unwrap();
        let p = pages(&memory);
        let owner = bootstrap(world, &p);
        let mut q = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
        let owner = owner
            .bootstrap_effects(&mut p.clone(), &mut ctx)
            .map_err(|(_, error)| error)
            .unwrap();
        drop(ctx);
        let mut q = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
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
        let body = frame
            .prepare_body_interface_expansion_event(1, "body", item, 8 << 20)
            .unwrap();
        assert_eq!(body.value(), &expected);
        assert_eq!(
            frame
                .commands
                .stage
                .as_ref()
                .unwrap()
                .indexed_published_event_count(&control)
                .unwrap(),
            0
        );
    }
}

#[test]
fn expansion_action_uses_actual_dynamic_state_instead_of_original_cell() {
    let world = world();
    assert!(matches!(
        hot(&world, "item"),
        DomainEvent::BodyInterfaceExpanded { .. }
    ));
    let mut updated = world.state.agents["body"].state.body_state.clone();
    updated.slot_capacity = 128;
    let mut expected_world = world.clone();
    expected_world
        .state
        .agents
        .get_mut("body")
        .unwrap()
        .state
        .body_state = updated.clone();
    let expected = hot(&expected_world, "item");
    assert!(matches!(
        &expected,
        DomainEvent::BodyInterfaceExpandRejected { .. }
    ));
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let p = pages(&memory);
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
    control
        .with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    let state = ctx.clone_tick_body_state_graph(&updated, 8 << 20)?;
                    frame
                        .agents
                        .contribute_body_state("body", state, frame.clock.time(), ctx)
                })
            })
        })
        .unwrap();
    let body = frame
        .prepare_body_interface_expansion_event(1, "body", "item", 8 << 20)
        .unwrap();
    assert_eq!(body.value(), &expected);
}
