//! Canonical dynamic-state fee transport, independent of action eligibility.
use super::*;
use crate::agent_state::AgentState;
use crate::world::paged_actions::tests::{quota, work};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::state::core_policy_transition::BodyScalarChange;

fn body(label: &str) -> AgentBodyState {
    AgentBodyState {
        frame_kind: label.repeat(64),
        slot_capacity: 7,
        slots: Vec::new(),
        expansion_level: 1,
        cargo_entries: Vec::new(),
    }
}
fn world() -> World {
    let mut world = World::new();
    world.state.agents.insert(
        "actor".into(),
        AgentCell::new(AgentState::new("actor", GeoPos::new(1, 2, 3)), 1),
    );
    world
}
fn update<C: FnMut() -> bool>(
    rows: &mut AgentRows<'_>,
    state: &AgentBodyState,
    now: u64,
    ctx: &mut ControlPageContext<'_, C>,
) {
    let owned = ctx.clone_tick_body_state_graph(state, 1 << 20).unwrap();
    let marker = ctx
        .memory_budget()
        .reserve(0, MemoryClass::Ordinary)
        .unwrap();
    let update = Update::new("actor", Admitted::new(owned, marker), ctx).unwrap();
    super::super::super::latest(
        &mut rows.body_states,
        &mut rows.body_state_structure,
        update,
        ctx,
    )
    .unwrap();
    rows.contribute_body_scalars("actor", BodyScalarChange::Touch, now, ctx)
        .unwrap();
}

#[test]
fn body_state_install_is_zero_allocation_and_retains_funding_across_two_ticks() {
    let memory = MemoryBudget::new(32 << 20, 0).unwrap();
    let mut world = world();
    let mut allocations = AgentFieldAllocations::default();
    for (index, next) in [body("first"), body("second")].into_iter().enumerate() {
        let mut q = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
        let mut rows = AgentRows::new(&world);
        update(&mut rows, &next, 10 + index as u64, &mut ctx);
        let mut expected = world.state.agents["actor"].clone();
        expected.state.body_state = next.clone();
        expected.last_active = 10 + index as u64;
        let prepared = PreparedAgentFields::prepare(rows, &allocations, &mut ctx).unwrap();
        assert_eq!(
            super::super::count_native_install_allocations(
                || prepared.install(&mut world, &mut allocations)
            ),
            0
        );
        assert_eq!(world.state.agents["actor"], expected);
        drop(ctx);
        let fee = allocations.body_states.entries[0]
            .1
            .as_ref()
            .expect("canonical body funding");
        assert!(fee.uses_budget(&memory));
        assert!(
            fee.bytes()
                >= world.state.agents["actor"]
                    .state
                    .body_state
                    .frame_kind
                    .capacity()
        );
        assert!(memory.used() > 0);
    }
    drop(world);
    assert!(
        memory.used() > 0,
        "canonical ledger still owns its actual reservations"
    );
    drop(allocations);
    assert_eq!(memory.used(), 0);
}

#[test]
fn dropped_prepare_keeps_old_canonical_graph_and_registration_retires_its_generation_fee() {
    let memory = MemoryBudget::new(32 << 20, 0).unwrap();
    let mut world = world();
    let mut allocations = AgentFieldAllocations::default();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let mut rows = AgentRows::new(&world);
    update(&mut rows, &body("old graph"), 2, &mut ctx);
    PreparedAgentFields::prepare(rows, &allocations, &mut ctx)
        .unwrap()
        .install(&mut world, &mut allocations);
    let retained = memory.used();
    let old = world.state.agents["actor"].clone();
    let old_pointer = world.state.agents["actor"]
        .state
        .body_state
        .frame_kind
        .as_ptr();
    let mut rows = AgentRows::new(&world);
    update(&mut rows, &body("discarded candidate"), 3, &mut ctx);
    let prepared = PreparedAgentFields::prepare(rows, &allocations, &mut ctx).unwrap();
    assert!(
        memory.used() > retained,
        "old and next graphs/metadata overlap before P"
    );
    drop(prepared);
    assert_eq!(memory.used(), retained);
    assert_eq!(world.state.agents["actor"], old);
    assert_eq!(
        world.state.agents["actor"]
            .state
            .body_state
            .frame_kind
            .as_ptr(),
        old_pointer
    );
    let mut rows = AgentRows::new(&world);
    rows.contribute_registration("actor", GeoPos::new(8, 9, 10), 4, 1 << 20, &mut ctx)
        .unwrap();
    let event = crate::DomainEvent::AgentRegistered {
        agent_id: "actor".into(),
        pos: GeoPos::new(8, 9, 10),
        registration_contract_version: 0,
    };
    rows.route_mailbox_data(&event, 1 << 20, &mut ctx).unwrap();
    let prepared = PreparedAgentFields::prepare(rows, &allocations, &mut ctx).unwrap();
    assert_eq!(
        super::super::count_native_install_allocations(
            || prepared.install(&mut world, &mut allocations)
        ),
        0
    );
    assert_eq!(
        world.state.agents["actor"].state.body_state,
        AgentBodyState::default()
    );
    assert!(
        allocations.body_states.entries[0].1.is_none(),
        "old generation's independent body fee retired after its cell"
    );
    drop(ctx);
    drop(world);
    drop(allocations);
    assert_eq!(memory.used(), 0);
}

#[test]
fn body_state_install_rejects_foreign_canonical_ledger_without_retiring_old_graph() {
    let memory = MemoryBudget::new(32 << 20, 0).unwrap();
    let foreign = MemoryBudget::new(32 << 20, 0).unwrap();
    let mut world = world();
    let mut allocations = AgentFieldAllocations::default();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let mut rows = AgentRows::new(&world);
    update(&mut rows, &body("canonical"), 2, &mut ctx);
    PreparedAgentFields::prepare(rows, &allocations, &mut ctx)
        .unwrap()
        .install(&mut world, &mut allocations);
    drop(ctx);
    let retained = memory.used();
    let old = world.state.agents["actor"].clone();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&foreign, &mut q, work(), 1_000_000, || false).unwrap();
    let mut rows = AgentRows::new(&world);
    update(&mut rows, &body("foreign candidate"), 3, &mut ctx);
    let error = PreparedAgentFields::prepare(rows, &allocations, &mut ctx)
        .err()
        .expect("foreign persistent funding");
    assert!(matches!(
        error,
        PagedActionError::Invalid("tick body state ledger pool")
    ));
    assert!(ctx.is_poisoned());
    assert_eq!(world.state.agents["actor"], old);
    assert_eq!(memory.used(), retained);
    drop(ctx);
    assert_eq!(foreign.used(), 0);
    drop(world);
    drop(allocations);
    assert_eq!(memory.used(), 0);
}

#[test]
fn body_state_install_pays_both_physical_key_drops_at_zero_n_minus_one_n() {
    use oasis7_formal_protocol::incremental_value::ValueTreeError;
    use oasis7_world_state::control_page_cbor::ControlPageError;
    // Spare capacity distinguishes actual allocation destruction from the
    // already-paid lookup/clone text lengths. Both are real physical Strings.
    let mut id = String::with_capacity(257);
    id.push_str("id");
    let mut update_key = String::with_capacity(113);
    update_key.push_str("old");
    let metadata = 2 * size_of::<String>();
    let n = metadata + id.capacity() + update_key.capacity();
    for available in [0, n - 1, n] {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut q = quota();
        let mut allowance = work();
        allowance.bytes_remaining = available as u64;
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, allowance, 1_000_000, || false).unwrap();
        let before = memory.used();
        let result = ctx.contribute(|ctx| pay_update_key_drop(&id, &update_key, ctx));
        if available < n {
            assert!(matches!(
                result,
                Err(PagedActionError::Page(ControlPageError::Value(
                    ValueTreeError::ResourceLimited("control consumer bytes")
                )))
            ));
            assert!(ctx.is_poisoned());
        } else {
            result.unwrap();
            assert!(!ctx.is_poisoned());
        }
        assert_eq!(memory.used(), before);
        assert_eq!(id, "id");
        assert_eq!(update_key, "old");
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}
