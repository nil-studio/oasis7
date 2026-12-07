//! Paid dynamic BodyState row tests through real owners and Ready preparation.
use super::*;
use crate::agent_cell::AgentCell;
use crate::agent_state::{
    AgentState, BodyModuleSlot, BodySlotType, CargoEntityEntry, CargoEntityKind,
};
use crate::world::paged_actions::tests::{quota, work};
use oasis7_agent_api::world_action::BodyKernelView;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::agent_state::AgentBodyState;
use oasis7_world_state::control_page_cbor::ControlPageContext;
use std::mem::size_of;

fn body_world() -> World {
    let mut world = World::new();
    let mut cell = AgentCell::new(AgentState::new("body-agent", GeoPos::new(1, 2, 3)), 1);
    cell.state.body_view = BodyKernelView {
        mass_kg: 41,
        radius_cm: 52,
        thrust_limit: 63,
        cross_section_cm2: 74,
    };
    cell.state.body_state.frame_kind = "retained-frame".into();
    cell.state.body_state.cargo_entries.push(CargoEntityEntry {
        entity_id: "interface-item".into(),
        entity_kind: CargoEntityKind::InterfaceModuleItem,
        quantity: 2,
        size_per_unit: 1,
    });
    world.state.agents.insert("body-agent".into(), cell);
    world
}

fn replacement_view() -> BodyKernelView {
    BodyKernelView {
        mass_kg: 111,
        radius_cm: 222,
        thrust_limit: 333,
        cross_section_cm2: 444,
    }
}

fn expanded_event(slot_id: &str, level: u16, capacity: u16) -> crate::DomainEvent {
    crate::DomainEvent::BodyInterfaceExpanded {
        agent_id: "body-agent".into(),
        slot_capacity: capacity,
        expansion_level: level,
        consumed_item_id: "interface-item".into(),
        new_slot_id: slot_id.into(),
        slot_type: BodySlotType::Universal,
    }
}

fn hot_expanded_state(source: &AgentBodyState, event: &crate::DomainEvent) -> AgentBodyState {
    let crate::DomainEvent::BodyInterfaceExpanded {
        slot_capacity,
        expansion_level,
        consumed_item_id,
        new_slot_id,
        slot_type,
        ..
    } = event
    else {
        panic!("expected an original BodyInterfaceExpanded event")
    };
    let mut expected = source.clone();
    expected
        .consume_interface_module_item(consumed_item_id)
        .expect("original reducer accepts available interface item");
    expected.slot_capacity = *slot_capacity;
    expected.expansion_level = *expansion_level;
    if !expected
        .slots
        .iter()
        .any(|slot| slot.slot_id == *new_slot_id)
    {
        expected.slots.push(BodyModuleSlot {
            slot_id: new_slot_id.clone(),
            slot_type: *slot_type,
            installed_module: None,
            locked: false,
        });
    }
    expected
}

fn physical_body_state_bytes(value: &AgentBodyState) -> usize {
    size_of::<AgentBodyState>()
        + value.frame_kind.capacity()
        + value.slots.capacity() * size_of::<BodyModuleSlot>()
        + value
            .slots
            .iter()
            .map(|slot| {
                slot.slot_id.capacity() + slot.installed_module.as_ref().map_or(0, String::capacity)
            })
            .sum::<usize>()
        + value.cargo_entries.capacity() * size_of::<CargoEntityEntry>()
        + value
            .cargo_entries
            .iter()
            .map(|entry| entry.entity_id.capacity())
            .sum::<usize>()
}

fn body_state_from_latest<C: FnMut() -> bool>(
    rows: &AgentRows<'_>,
    id: &str,
    event: &crate::DomainEvent,
    ctx: &mut ControlPageContext<'_, C>,
) -> OwnedTickBodyState {
    let read = rows.read(id, ctx).unwrap().expect("body target exists");
    ctx.prepare_tick_body_interface_expansion(read.body_state(), event, 1 << 20)
        .unwrap()
        .unwrap()
}

fn registered_event(id: &str, pos: GeoPos) -> crate::DomainEvent {
    crate::DomainEvent::AgentRegistered {
        agent_id: id.into(),
        pos,
        registration_contract_version: 0,
    }
}

#[test]
fn latest_body_state_moves_and_scalar_rows_survive_replacements_until_reregistration() {
    use super::super::install::{
        AgentFieldAllocations, PreparedAgentFields, count_native_install_allocations,
    };

    let mut world = body_world();
    let canonical_before = serde_cbor::to_vec(&world.state).unwrap();
    let initial_body = world.state.agents["body-agent"].state.body_state.clone();
    let memory = MemoryBudget::new(32 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut rows = AgentRows::new(&world);

    let move_one = GeoPos::new(4, 5, 6);
    let move_two = GeoPos::new(7, 8, 9);
    rows.contribute_move("body-agent", move_one, 2, &mut ctx)
        .unwrap();
    let view = replacement_view();
    rows.contribute_body_scalars("body-agent", BodyScalarChange::Replace(&view), 3, &mut ctx)
        .unwrap();
    rows.contribute_body_scalars("body-agent", BodyScalarChange::Touch, 4, &mut ctx)
        .unwrap();
    rows.contribute_move("body-agent", move_two, 5, &mut ctx)
        .unwrap();

    let first_event = expanded_event("paid-slot-8", 1, 8);
    let first_expected = hot_expanded_state(&initial_body, &first_event);
    let before_first_owner = memory.used();
    let first_owner = body_state_from_latest(&rows, "body-agent", &first_event, &mut ctx);
    let first_owner_bytes = physical_body_state_bytes(first_owner.value());
    assert_eq!(memory.used(), before_first_owner + first_owner_bytes);
    assert_ne!(&first_expected, &initial_body);
    rows.contribute_body_state("body-agent", first_owner, 6, &mut ctx)
        .unwrap();
    {
        let latest = rows.read("body-agent", &mut ctx).unwrap().unwrap();
        assert_eq!(latest.body_state(), &first_expected);
        assert_eq!(latest.body_view(), &view);
        assert_eq!(latest.position(), move_two);
        assert_eq!(latest.last_active(), 6);
    }

    let second_event = expanded_event("paid-slot-9", 2, 9);
    let second_expected = hot_expanded_state(&first_expected, &second_event);
    let before_second_owner = memory.used();
    let second_owner = body_state_from_latest(&rows, "body-agent", &second_event, &mut ctx);
    let second_owner_bytes = physical_body_state_bytes(second_owner.value());
    assert_eq!(
        memory.used(),
        before_second_owner + second_owner_bytes,
        "the old latest graph remains funded while the next clone is prepared",
    );
    assert_ne!(second_owner.value(), &first_expected);
    let both_latest_graphs = memory.used();
    rows.contribute_body_state("body-agent", second_owner, 7, &mut ctx)
        .unwrap();
    assert_eq!(
        memory.used(),
        both_latest_graphs - first_owner_bytes,
        "old graph fee returns only after its physical replacement",
    );
    {
        let latest = rows.read("body-agent", &mut ctx).unwrap().unwrap();
        assert_eq!(latest.body_state(), &second_expected);
        assert_eq!(latest.body_view(), &view);
        assert_eq!(latest.position(), move_two);
        assert_eq!(latest.last_active(), 7);
    }
    assert_eq!(
        second_expected.cargo_entries.len(),
        initial_body.cargo_entries.len() - 1,
        "the original consumption reducer removes the exhausted row",
    );

    // A new canonical registration generation clears the old body and scalar
    // candidates after paying their real destruction work.
    let new_pos = GeoPos::new(13, 14, 15);
    rows.contribute_registration("body-agent", new_pos, 8, 1 << 20, &mut ctx)
        .unwrap();
    let registration = registered_event("body-agent", new_pos);
    assert!(
        rows.try_registered_mailbox_append(&registration, 1 << 20, &mut ctx)
            .unwrap()
    );
    assert!(rows.body_states.is_empty());
    assert!(rows.bodies.is_empty());
    assert!(rows.values.is_empty());
    {
        let latest = rows.read("body-agent", &mut ctx).unwrap().unwrap();
        let registered = AgentState::new("body-agent", new_pos);
        assert_eq!(latest.body_state(), &registered.body_state);
        assert_eq!(latest.body_view(), &registered.body_view);
        assert_eq!(latest.position(), new_pos);
        assert_eq!(latest.last_active(), 8);
    }
    assert_eq!(serde_cbor::to_vec(&world.state).unwrap(), canonical_before);

    let mut allocations = AgentFieldAllocations::default();
    let prepared = PreparedAgentFields::prepare(rows, &allocations, &mut ctx).unwrap();
    assert_eq!(serde_cbor::to_vec(&world.state).unwrap(), canonical_before);
    drop(ctx);
    assert_eq!(
        count_native_install_allocations(|| prepared.install(&mut world, &mut allocations)),
        0,
        "prepared actor/body installation allocated",
    );
    let cell = &world.state.agents["body-agent"];
    let registered = AgentState::new("body-agent", new_pos);
    assert_eq!(cell.state.body_state, registered.body_state);
    assert_eq!(cell.state.body_view, registered.body_view);
    assert_eq!(cell.state.pos, new_pos);
    assert_eq!(cell.last_active, 8);
    assert_eq!(cell.mailbox.front(), Some(&registration));

    // The next candidate begins from the just-installed canonical body fields.
    let mut next_io = quota();
    let mut next_ctx =
        ControlPageContext::new(&memory, &mut next_io, work(), 1_000_000, || false).unwrap();
    let next_rows = AgentRows::new(&world);
    let next = next_rows
        .read("body-agent", &mut next_ctx)
        .unwrap()
        .unwrap();
    assert_eq!(next.body_state(), &registered.body_state);
    assert_eq!(next.body_view(), &registered.body_view);
    assert_eq!(next.last_active(), 8);
    drop(next_rows);
    drop(next_ctx);
    drop(world);
    drop(allocations);
    assert_eq!(memory.used(), 0);
}

#[test]
fn registered_only_agent_installs_its_actual_dynamic_body_state_without_allocating() {
    use super::super::install::{
        AgentFieldAllocations, PreparedAgentFields, count_native_install_allocations,
    };

    let mut world = World::new();
    let canonical_before = serde_cbor::to_vec(&world.state).unwrap();
    let memory = MemoryBudget::new(32 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut rows = AgentRows::new(&world);
    let pos = GeoPos::new(1, 2, 3);
    rows.contribute_registration("new-body", pos, 2, 1 << 20, &mut ctx)
        .unwrap();
    let registration = registered_event("new-body", pos);
    assert!(
        rows.try_registered_mailbox_append(&registration, 1 << 20, &mut ctx)
            .unwrap()
    );

    let expected = AgentState::new("new-body", pos).body_state;
    let owner = {
        let current = rows.read("new-body", &mut ctx).unwrap().unwrap();
        ctx.clone_tick_body_state_graph(current.body_state(), 1 << 20)
            .unwrap()
    };
    rows.contribute_body_state("new-body", owner, 3, &mut ctx)
        .unwrap();
    {
        let latest = rows.read("new-body", &mut ctx).unwrap().unwrap();
        assert_eq!(latest.body_state(), &expected);
        assert_eq!(
            latest.body_view(),
            &AgentState::new("new-body", pos).body_view
        );
        assert_eq!(latest.last_active(), 3);
    }
    assert_eq!(serde_cbor::to_vec(&world.state).unwrap(), canonical_before);

    let mut allocations = AgentFieldAllocations::default();
    let prepared = PreparedAgentFields::prepare(rows, &allocations, &mut ctx).unwrap();
    assert!(world.state.agents.is_empty());
    assert_eq!(serde_cbor::to_vec(&world.state).unwrap(), canonical_before);
    drop(ctx);
    assert_eq!(
        count_native_install_allocations(|| prepared.install(&mut world, &mut allocations)),
        0,
        "registered-only body-state installation allocated",
    );
    let cell = &world.state.agents["new-body"];
    assert_eq!(cell.state.body_state, expected);
    assert_eq!(
        cell.state.body_view,
        AgentState::new("new-body", pos).body_view
    );
    assert_eq!(cell.state.pos, pos);
    assert_eq!(cell.last_active, 3);
    assert_eq!(cell.mailbox.front(), Some(&registration));

    let mut next_io = quota();
    let mut next_ctx =
        ControlPageContext::new(&memory, &mut next_io, work(), 1_000_000, || false).unwrap();
    let next_rows = AgentRows::new(&world);
    let next = next_rows.read("new-body", &mut next_ctx).unwrap().unwrap();
    assert_eq!(next.body_state(), &expected);
    assert_eq!(next.last_active(), 3);
    drop(next_rows);
    drop(next_ctx);
    drop(world);
    drop(allocations);
    assert_eq!(memory.used(), 0);
}

#[test]
fn low_work_and_foreign_pool_failures_poison_and_refund_body_state_owners() {
    let world = body_world();
    let canonical_before = serde_cbor::to_vec(&world.state).unwrap();
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let mut io = quota();
    let mut rows = AgentRows::new(&world);

    let mut staging =
        ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let owned = {
        let current = rows.read("body-agent", &mut staging).unwrap().unwrap();
        staging
            .clone_tick_body_state_graph(current.body_state(), 1 << 20)
            .unwrap()
    };
    drop(staging);
    let owned_bytes = memory.used();
    let mut starved_work = work();
    starved_work.visits_remaining = 0;
    let mut ctx =
        ControlPageContext::new(&memory, &mut io, starved_work, 1_000_000, || false).unwrap();
    let baseline = memory.used();
    let low_work = rows.contribute_body_state("body-agent", owned, 2, &mut ctx);
    assert!(low_work.is_err());
    assert!(ctx.is_poisoned());
    assert!(rows.body_states.is_empty());
    assert!(rows.bodies.is_empty());
    assert_eq!(memory.used(), baseline - owned_bytes);
    drop(ctx);
    assert_eq!(memory.used(), 0);

    let foreign = MemoryBudget::new(16 << 20, 0).unwrap();
    let mut foreign_io = quota();
    let mut foreign_ctx =
        ControlPageContext::new(&foreign, &mut foreign_io, work(), 1_000_000, || false).unwrap();
    let foreign_owned = {
        let current = rows.read("body-agent", &mut foreign_ctx).unwrap().unwrap();
        foreign_ctx
            .clone_tick_body_state_graph(current.body_state(), 1 << 20)
            .unwrap()
    };
    drop(foreign_ctx);
    assert!(foreign.used() > 0);

    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let baseline = memory.used();
    let pool_failure = rows.contribute_body_state("body-agent", foreign_owned, 3, &mut ctx);
    assert!(matches!(pool_failure, Err(PagedActionError::Invalid(_))));
    assert!(ctx.is_poisoned());
    assert!(rows.body_states.is_empty());
    assert!(rows.bodies.is_empty());
    assert_eq!(memory.used(), baseline);
    assert_eq!(foreign.used(), 0, "rejected foreign graph fee was retained");
    assert_eq!(serde_cbor::to_vec(&world.state).unwrap(), canonical_before);
    drop(ctx);
    drop(rows);
    drop(world);
    assert_eq!(memory.used(), 0);
}
