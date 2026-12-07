//! Actual sparse read/install ordering, not action eligibility or full E.
use super::*;
use crate::agent_state::AgentState;
use crate::world::paged_actions::tests::{quota, work};
use oasis7_agent_api::world_action::BodyKernelView;
use oasis7_proto::memory_budget::MemoryBudget;

fn world() -> World {
    let mut world = World::new();
    let mut cell = AgentCell::new(AgentState::new("body", GeoPos::new(1, 2, 3)), 1);
    cell.state.body_state.frame_kind = "retained frame".repeat(64);
    world.state.agents.insert("body".into(), cell);
    world
}

fn replacement() -> BodyKernelView {
    // Scalar reducer DATA deliberately bypasses the action guard. Its producer
    // must have applied the original guard at the original action phase.
    BodyKernelView {
        mass_kg: 123,
        radius_cm: 0,
        thrust_limit: 8,
        cross_section_cm2: 9,
    }
}

#[test]
fn two_moves_replace_touch_and_later_move_preserve_latest_body_and_reregistration_resets_it() {
    let base = world();
    let original = serde_cbor::to_vec(&base.state).unwrap();
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let mut rows = AgentRows::new(&base);
    rows.contribute_move("body", GeoPos::new(4, 5, 6), 2, &mut ctx)
        .unwrap();
    rows.contribute_move("body", GeoPos::new(7, 8, 9), 3, &mut ctx)
        .unwrap();
    let view = replacement();
    rows.contribute_body_scalars("body", BodyScalarChange::Replace(&view), 4, &mut ctx)
        .unwrap();
    rows.contribute_body_scalars("body", BodyScalarChange::Touch, 5, &mut ctx)
        .unwrap();
    let current = rows.read("body", &mut ctx).unwrap().unwrap();
    assert_eq!(current.position(), GeoPos::new(7, 8, 9));
    assert_eq!(current.body_view(), &view);
    assert_eq!(current.last_active(), 5);
    assert!(std::ptr::eq(
        current.body_state(),
        &base.state.agents["body"].state.body_state
    ));
    rows.contribute_move("body", GeoPos::new(10, 11, 12), 6, &mut ctx)
        .unwrap();
    let current = rows.read("body", &mut ctx).unwrap().unwrap();
    assert_eq!(current.body_view(), &view);
    assert_eq!(current.last_active(), 6);
    rows.contribute_registration("body", GeoPos::new(13, 14, 15), 7, 1 << 20, &mut ctx)
        .unwrap();
    let current = rows.read("body", &mut ctx).unwrap().unwrap();
    assert_eq!(current.position(), GeoPos::new(13, 14, 15));
    assert_eq!(current.last_active(), 7);
    assert_eq!(
        current.body_view(),
        &AgentState::new("body", GeoPos::new(13, 14, 15)).body_view
    );
    assert!(rows.bodies.is_empty());
    assert_eq!(serde_cbor::to_vec(&base.state).unwrap(), original);
    drop(ctx);
    assert!(memory.used() > 0);
    drop(rows);
    assert_eq!(memory.used(), 0);
}

#[test]
fn actual_prepared_actor_install_moves_body_fields_without_allocating_and_preserves_other_fields() {
    use super::super::install::{
        AgentFieldAllocations, PreparedAgentFields, count_native_install_allocations,
    };
    let mut world = world();
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let mut rows = AgentRows::new(&world);
    let view = replacement();
    rows.contribute_move("body", GeoPos::new(4, 5, 6), 2, &mut ctx)
        .unwrap();
    rows.contribute_body_scalars("body", BodyScalarChange::Replace(&view), 3, &mut ctx)
        .unwrap();
    rows.contribute_body_scalars("body", BodyScalarChange::Touch, 4, &mut ctx)
        .unwrap();
    rows.contribute_move("body", GeoPos::new(7, 8, 9), 5, &mut ctx)
        .unwrap();
    let mut expected = world.state.agents["body"].clone();
    expected.state.body_view = view;
    expected.state.pos = GeoPos::new(7, 8, 9);
    expected.last_active = 5;
    let mut allocations = AgentFieldAllocations::default();
    let prepared = PreparedAgentFields::prepare(rows, &allocations, &mut ctx).unwrap();
    assert_ne!(world.state.agents["body"], expected);
    assert_eq!(
        count_native_install_allocations(|| prepared.install(&mut world, &mut allocations)),
        0
    );
    assert_eq!(world.state.agents["body"], expected);
    drop(ctx);
    drop(allocations);
    assert_eq!(memory.used(), 0);
}

#[test]
fn absent_body_event_target_keeps_original_error_owner_and_poison_without_creating_a_cell() {
    let world = World::new();
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let mut rows = AgentRows::new(&world);
    let error = rows
        .contribute_body_scalars("missing", BodyScalarChange::Touch, 3, &mut ctx)
        .unwrap_err();
    let PagedActionError::Effects(error) = error else {
        panic!("funded original body reducer error")
    };
    assert_eq!(
        error.world_error(),
        Some(&crate::WorldError::AgentNotFound {
            agent_id: "missing".into()
        })
    );
    assert!(ctx.is_poisoned());
    assert!(rows.bodies.is_empty());
    assert!(world.state.agents.is_empty());
    drop(ctx);
    drop(rows);
    assert!(memory.used() > 0);
    drop(error);
    assert_eq!(memory.used(), 0);
}

#[test]
fn registered_only_body_target_is_in_the_prepared_native_map_before_body_install() {
    use super::super::install::{
        AgentFieldAllocations, PreparedAgentFields, count_native_install_allocations,
    };
    let mut world = World::new();
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let mut rows = AgentRows::new(&world);
    let pos = GeoPos::new(1, 2, 3);
    rows.contribute_registration("new-body", pos, 2, 1 << 20, &mut ctx)
        .unwrap();
    let first = crate::DomainEvent::AgentRegistered {
        agent_id: "new-body".into(),
        pos,
        registration_contract_version: 0,
    };
    rows.route_mailbox_data(&first, 1 << 20, &mut ctx).unwrap();
    let view = replacement();
    rows.contribute_body_scalars("new-body", BodyScalarChange::Replace(&view), 3, &mut ctx)
        .unwrap();
    let mut allocations = AgentFieldAllocations::default();
    let prepared = PreparedAgentFields::prepare(rows, &allocations, &mut ctx).unwrap();
    assert!(world.state.agents.is_empty());
    assert_eq!(
        count_native_install_allocations(|| prepared.install(&mut world, &mut allocations)),
        0
    );
    let cell = &world.state.agents["new-body"];
    assert_eq!(cell.state.body_view, view);
    assert_eq!(cell.state.pos, pos);
    assert_eq!(cell.last_active, 3);
    assert_eq!(cell.mailbox.front(), Some(&first));
    drop(ctx);
    assert!(memory.used() > 0);
    drop(world);
    drop(allocations);
    assert_eq!(memory.used(), 0);
}
