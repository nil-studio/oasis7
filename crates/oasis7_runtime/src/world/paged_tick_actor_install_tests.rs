//! Actor-field Ready preparation tests. These exercise private field transport
//! only; they do not qualify a FIFO/Rule decision or a complete ordinary tick.
use super::*;
use crate::agent_state::AgentState;
use crate::world::movement_plan::MovementPlan;
use crate::world::paged_actions::tests::{quota, work};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::control_page_cbor::ControlPageError;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    static TRACK_ALLOCATIONS: Cell<bool> = const { Cell::new(false) };
    static ALLOCATION_COUNT: Cell<usize> = const { Cell::new(0) };
}

struct CountingAllocator;

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let result = unsafe { System.alloc(layout) };
        if !result.is_null() {
            TRACK_ALLOCATIONS.with(|tracking| {
                if tracking.get() {
                    ALLOCATION_COUNT.with(|count| count.set(count.get() + 1));
                }
            });
        }
        result
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let result = unsafe { System.alloc_zeroed(layout) };
        if !result.is_null() {
            TRACK_ALLOCATIONS.with(|tracking| {
                if tracking.get() {
                    ALLOCATION_COUNT.with(|count| count.set(count.get() + 1));
                }
            });
        }
        result
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let result = unsafe { System.realloc(ptr, layout, new_size) };
        if !result.is_null() {
            TRACK_ALLOCATIONS.with(|tracking| {
                if tracking.get() {
                    ALLOCATION_COUNT.with(|count| count.set(count.get() + 1));
                }
            });
        }
        result
    }
}

#[global_allocator]
static TEST_ALLOCATOR: CountingAllocator = CountingAllocator;

pub(in crate::world) fn count_native_install_allocations(install: impl FnOnce()) -> usize {
    TRACK_ALLOCATIONS.with(|tracking| tracking.set(false));
    ALLOCATION_COUNT.with(|count| count.set(0));
    TRACK_ALLOCATIONS.with(|tracking| tracking.set(true));
    install();
    TRACK_ALLOCATIONS.with(|tracking| tracking.set(false));
    ALLOCATION_COUNT.with(Cell::get)
}

fn registered_event(id: &str, pos: GeoPos) -> crate::DomainEvent {
    crate::DomainEvent::AgentRegistered {
        agent_id: id.to_owned(),
        pos,
        registration_contract_version: 0,
    }
}

fn stage_registration<C: FnMut() -> bool>(
    rows: &mut AgentRows<'_>,
    id: &str,
    pos: GeoPos,
    ctx: &mut ControlPageContext<'_, C>,
) {
    rows.contribute_registration(id, pos, 9, 1 << 20, ctx)
        .unwrap();
    let event = registered_event(id, pos);
    assert!(
        rows.try_registered_mailbox_append(&event, 1 << 20, ctx)
            .unwrap()
    );
}

fn placeholder_is_heapless(cell: &AgentCell) {
    assert_eq!(cell.state.agent_id.capacity(), 0);
    assert_eq!(cell.state.body.kind.capacity(), 0);
    assert!(cell.state.resources.amounts.is_empty());
    assert_eq!(cell.state.body_state.frame_kind.capacity(), 0);
    assert_eq!(cell.state.body_state.slots.capacity(), 0);
    assert_eq!(cell.state.body_state.cargo_entries.capacity(), 0);
    assert_eq!(cell.mailbox.capacity(), 0);
}

#[test]
fn registration_move_installs_without_allocation_and_next_rows_read_canonical_cell() {
    let mut world = World::new();
    let mut original = AgentCell::new(AgentState::new("covered", GeoPos::new(1, 2, 3)), 2);
    original
        .state
        .resources
        .set(ResourceKind::Electricity, 77)
        .unwrap();
    world.state.agents.insert("covered".into(), original);
    let before = serde_cbor::to_vec(&world.state).unwrap();
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut rows = AgentRows::new(&world);

    let registered = GeoPos::new(4, 5, 6);
    stage_registration(&mut rows, "new", registered, &mut ctx);
    let next = GeoPos::new(7, 8, 9);
    assert_eq!(
        rows.plan_movement("new", next, &[], &mut ctx).unwrap(),
        MovementPlan::Move {
            from: registered,
            to: next,
        }
    );
    rows.contribute_move("new", next, 10, &mut ctx).unwrap();

    // Replacing an existing key drops the old whole cell. Its movement is
    // intentionally superseded by the newly registered canonical cell.
    rows.contribute_move("covered", GeoPos::new(10, 11, 12), 10, &mut ctx)
        .unwrap();
    let covered = GeoPos::new(13, 14, 15);
    stage_registration(&mut rows, "covered", covered, &mut ctx);

    let mut allocations = AgentFieldAllocations::default();
    let prepared = PreparedAgentFields::prepare(rows, &allocations, &mut ctx).unwrap();
    assert_eq!(serde_cbor::to_vec(&world.state).unwrap(), before);
    drop(ctx);

    assert_eq!(
        count_native_install_allocations(|| prepared.install(&mut world, &mut allocations)),
        0,
        "native Ready actor installation allocated",
    );

    assert_eq!(world.state.agents["new"].state.pos, next);
    assert_eq!(world.state.agents["new"].last_active, 10);
    assert_eq!(
        world.state.agents["new"].mailbox.front(),
        Some(&registered_event("new", registered)),
    );
    assert_eq!(world.state.agents["covered"].state.pos, covered);
    assert_eq!(world.state.agents["covered"].last_active, 9);
    assert_eq!(
        world.state.agents["covered"]
            .state
            .resources
            .get(ResourceKind::Electricity),
        0,
        "replacement must not retain the old cell's resource value",
    );
    assert_eq!(
        world.state.agents["covered"].mailbox.front(),
        Some(&registered_event("covered", covered)),
    );

    // A fresh read family sees the installed canonical cell and its Move fields
    // on the following tick, rather than depending on a stale delta overlay.
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let next_rows = AgentRows::new(&world);
    let read = next_rows.read("new", &mut ctx).unwrap().unwrap();
    assert_eq!(read.position(), next);
    assert_eq!(read.last_active(), 10);
    assert_eq!(
        read.mailbox().get(0, &mut ctx).unwrap(),
        Some(&registered_event("new", registered))
    );
    drop(next_rows);
    drop(ctx);
    drop(world);
    drop(allocations);
    assert_eq!(memory.used(), 0);
}

#[test]
fn move_only_preparation_keeps_native_map_and_install_allocates_nothing() {
    let mut world = World::new();
    world.state.agents.insert(
        "actor".into(),
        AgentCell::new(AgentState::new("actor", GeoPos::new(1, 2, 3)), 2),
    );
    let before_mailbox = world.state.agents["actor"].mailbox.clone();
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut rows = AgentRows::new(&world);
    let target = GeoPos::new(4, 5, 6);
    rows.contribute_move("actor", target, 11, &mut ctx).unwrap();

    let mut allocations = AgentFieldAllocations::default();
    let prepared = PreparedAgentFields::prepare(rows, &allocations, &mut ctx).unwrap();
    assert!(
        prepared.registrations.is_none(),
        "Move rebuilt the native map"
    );
    drop(ctx);
    assert_eq!(
        count_native_install_allocations(|| prepared.install(&mut world, &mut allocations)),
        0,
        "native Move field installation allocated",
    );
    assert_eq!(world.state.agents["actor"].state.pos, target);
    assert_eq!(world.state.agents["actor"].last_active, 11);
    assert_eq!(world.state.agents["actor"].mailbox, before_mailbox);
    drop(world);
    drop(allocations);
    assert_eq!(memory.used(), 0);
}

#[test]
fn placeholder_is_heapless_and_never_becomes_a_registered_cell() {
    let cell = unread_agent_slot();
    placeholder_is_heapless(&cell);
    drop(cell);

    let world = World::new();
    let before = serde_cbor::to_vec(&world.state).unwrap();
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut rows = AgentRows::new(&world);
    rows.contribute_registration("missing-event", GeoPos::new(1, 2, 3), 9, 1 << 20, &mut ctx)
        .unwrap();
    let error = PreparedAgentFields::prepare(rows, &AgentFieldAllocations::default(), &mut ctx)
        .err()
        .expect("registration without its actual mailbox DATA was accepted");
    assert!(matches!(error, PagedActionError::Invalid(_)));
    assert!(ctx.is_poisoned());
    assert_eq!(serde_cbor::to_vec(&world.state).unwrap(), before);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn dropping_prepared_registration_returns_fees_without_mutating_world() {
    let world = World::new();
    let before = serde_cbor::to_vec(&world.state).unwrap();
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut rows = AgentRows::new(&world);
    stage_registration(&mut rows, "new", GeoPos::new(1, 2, 3), &mut ctx);
    let prepared =
        PreparedAgentFields::prepare(rows, &AgentFieldAllocations::default(), &mut ctx).unwrap();
    drop(prepared);
    assert_eq!(serde_cbor::to_vec(&world.state).unwrap(), before);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn low_work_aborts_before_candidate_can_be_installed() {
    let world = World::new();
    let before = serde_cbor::to_vec(&world.state).unwrap();
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let mut io = quota();
    let mut staging =
        ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut rows = AgentRows::new(&world);
    stage_registration(&mut rows, "new", GeoPos::new(1, 2, 3), &mut staging);
    drop(staging);

    let mut starved_work = work();
    starved_work.visits_remaining = 0;
    let mut ctx =
        ControlPageContext::new(&memory, &mut io, starved_work, 1_000_000, || false).unwrap();
    let error = PreparedAgentFields::prepare(rows, &AgentFieldAllocations::default(), &mut ctx)
        .err()
        .expect("zero-work actor preparation succeeded");
    assert!(matches!(
        error,
        PagedActionError::Page(ControlPageError::Value(_))
    ));
    assert!(ctx.is_poisoned());
    assert_eq!(serde_cbor::to_vec(&world.state).unwrap(), before);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn low_memory_aborts_before_candidate_can_be_installed() {
    let limit = 128 << 10;
    let world = World::new();
    let before = serde_cbor::to_vec(&world.state).unwrap();
    let memory = MemoryBudget::new(limit, 0).unwrap();
    let mut io = quota();
    let mut staging =
        ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut rows = AgentRows::new(&world);
    stage_registration(&mut rows, "new", GeoPos::new(1, 2, 3), &mut staging);
    drop(staging);

    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let available = limit - memory.used();
    let blocker = memory
        .reserve(available - 1, MemoryClass::Ordinary)
        .unwrap();
    let error = PreparedAgentFields::prepare(rows, &AgentFieldAllocations::default(), &mut ctx)
        .err()
        .expect("actor preparation succeeded with less than its holder fee");
    assert!(matches!(error, PagedActionError::Execution(_)));
    assert!(ctx.is_poisoned());
    assert_eq!(serde_cbor::to_vec(&world.state).unwrap(), before);
    drop(blocker);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn actor_preparation_reservation_failure_poisons_and_forbids_retry() {
    let limit = 128 << 10;
    let world = World::new();
    let before = serde_cbor::to_vec(&world.state).unwrap();
    let memory = MemoryBudget::new(limit, 0).unwrap();
    let mut io = quota();
    let mut staging =
        ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut rows = AgentRows::new(&world);
    stage_registration(&mut rows, "new", GeoPos::new(1, 2, 3), &mut staging);
    drop(staging);

    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let remaining_for_prepare = std::mem::size_of::<PreparedAgentFields>()
        + std::mem::size_of::<Update<AgentCell>>()
        + "new".len()
        - 1;
    let available = limit - memory.used();
    assert!(available > remaining_for_prepare);
    let before_prepare = memory.used();
    let blocker = memory
        .reserve(available - remaining_for_prepare, MemoryClass::Ordinary)
        .unwrap();

    let error = PreparedAgentFields::prepare(rows, &AgentFieldAllocations::default(), &mut ctx)
        .err()
        .expect("actor preparation reservation unexpectedly succeeded");
    assert!(matches!(error, PagedActionError::Execution(_)));
    assert!(ctx.is_poisoned());

    // The consumed AgentRows value makes row-level retries unrepresentable;
    // the operation boundary also rejects any same-context continuation.
    let retry = ctx.contribute(|_| Ok::<_, PagedActionError>(()));
    assert!(matches!(
        retry,
        Err(PagedActionError::Page(ControlPageError::Poisoned))
    ));
    assert_eq!(serde_cbor::to_vec(&world.state).unwrap(), before);

    drop(blocker);
    assert!(
        memory.used() < before_prepare,
        "consumed row fees were retained"
    );
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn sparse_mailbox_base_fifo_two_ticks_and_reregistration_install_without_allocation() {
    let mut world = World::new();
    let pos = GeoPos::new(1, 2, 3);
    let first = registered_event("base", pos);
    let mut cell = AgentCell::new(AgentState::new("base", pos), 0);
    cell.mailbox.reserve(8);
    cell.mailbox.push_back(first.clone());
    world.state.agents.insert("base".into(), cell);
    let memory = MemoryBudget::new(32 << 20, 0).unwrap();
    let mut allocations = AgentFieldAllocations::default();
    for tick in 0..3 {
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let mut rows = AgentRows::new(&world);
        if tick == 2 {
            stage_registration(&mut rows, "base", GeoPos::new(8, 8, 8), &mut ctx);
        }
        let event = crate::DomainEvent::AgentMoved {
            agent_id: "base".into(),
            from: pos,
            to: GeoPos::new(tick, 0, 0),
        };
        assert!(
            rows.append_mailbox_data("base", &event, 1 << 20, &mut ctx)
                .unwrap()
        );
        let read = rows.read("base", &mut ctx).unwrap().unwrap();
        let expected_len = if tick == 2 { 2 } else { tick as usize + 2 };
        assert_eq!(read.mailbox().len(&mut ctx).unwrap(), expected_len);
        assert_eq!(
            read.mailbox().get(expected_len - 1, &mut ctx).unwrap(),
            Some(&event)
        );
        if tick < 2 {
            assert_eq!(read.mailbox().get(0, &mut ctx).unwrap(), Some(&first));
        }
        let prepared = PreparedAgentFields::prepare(rows, &allocations, &mut ctx).unwrap();
        drop(ctx);
        assert_eq!(
            count_native_install_allocations(|| prepared.install(&mut world, &mut allocations)),
            0
        );
        assert_eq!(world.state.agents["base"].mailbox.len(), expected_len);
        assert_eq!(world.state.agents["base"].mailbox.back(), Some(&event));
        if tick == 2 {
            assert_eq!(
                world.state.agents["base"].mailbox.front(),
                Some(&registered_event("base", GeoPos::new(8, 8, 8)))
            );
        }
        assert!(memory.used() > 0);
    }
    drop(world);
    drop(allocations);
    assert_eq!(memory.used(), 0);
}

#[test]
fn mailbox_pending_drop_and_failed_prepare_do_not_mutate_base_or_retire_canonical_graph() {
    let mut world = World::new();
    let pos = GeoPos::new(0, 0, 0);
    world.state.agents.insert(
        "base".into(),
        AgentCell::new(AgentState::new("base", pos), 0),
    );
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let mut allocations = AgentFieldAllocations::default();
    let event = registered_event("base", pos);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut rows = AgentRows::new(&world);
    rows.append_mailbox_data("base", &event, 1 << 20, &mut ctx)
        .unwrap();
    let prepared = PreparedAgentFields::prepare(rows, &allocations, &mut ctx).unwrap();
    drop(ctx);
    prepared.install(&mut world, &mut allocations);
    let baseline = memory.used();
    let before = serde_cbor::to_vec(&world.state).unwrap();
    for prepare in [false, true] {
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let mut rows = AgentRows::new(&world);
        rows.append_mailbox_data("base", &event, 1 << 20, &mut ctx)
            .unwrap();
        if prepare {
            let pending = PreparedAgentFields::prepare(rows, &allocations, &mut ctx).unwrap();
            drop(pending);
        } else {
            drop(rows);
        }
        drop(ctx);
        assert_eq!(memory.used(), baseline);
        assert_eq!(serde_cbor::to_vec(&world.state).unwrap(), before);
    }
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut rows = AgentRows::new(&world);
    rows.append_mailbox_data("base", &event, 1 << 20, &mut ctx)
        .unwrap();
    drop(ctx);
    let mut exhausted = work();
    exhausted.visits_remaining = 0;
    let mut ctx =
        ControlPageContext::new(&memory, &mut io, exhausted, 1_000_000, || false).unwrap();
    assert!(PreparedAgentFields::prepare(rows, &allocations, &mut ctx).is_err());
    assert!(ctx.is_poisoned());
    drop(ctx);
    assert_eq!(memory.used(), baseline);
    assert_eq!(serde_cbor::to_vec(&world.state).unwrap(), before);
    drop(world);
    drop(allocations);
    assert_eq!(memory.used(), 0);
}

#[test]
fn mailbox_cancel_foreign_pool_and_unwind_preserve_canonical_source() {
    let mut world = World::new();
    let pos = GeoPos::new(1, 2, 3);
    world.state.agents.insert(
        "base".into(),
        AgentCell::new(AgentState::new("base", pos), 0),
    );
    let before = serde_cbor::to_vec(&world.state).unwrap();
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let foreign = MemoryBudget::new(16 << 20, 0).unwrap();
    let allocations = AgentFieldAllocations::default();
    let event = registered_event("base", pos);
    for mode in 0..3 {
        let cancelled = Cell::new(false);
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || cancelled.get())
                .unwrap();
        let mut rows = AgentRows::new(&world);
        rows.append_mailbox_data("base", &event, 1 << 20, &mut ctx)
            .unwrap();
        match mode {
            0 => {
                cancelled.set(true);
                assert!(PreparedAgentFields::prepare(rows, &allocations, &mut ctx).is_err());
                assert!(ctx.is_poisoned());
                drop(ctx);
            }
            1 => {
                drop(ctx);
                let mut io = quota();
                let mut other =
                    ControlPageContext::new(&foreign, &mut io, work(), 1_000_000, || false)
                        .unwrap();
                assert!(matches!(
                    PreparedAgentFields::prepare(rows, &allocations, &mut other),
                    Err(PagedActionError::Invalid("tick mailbox delta pool"))
                ));
                assert!(other.is_poisoned());
                drop(other);
            }
            _ => {
                let pending = PreparedAgentFields::prepare(rows, &allocations, &mut ctx).unwrap();
                drop(ctx);
                assert!(
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                        let _owned = pending;
                        panic!("drop prepared mailbox before P");
                    }))
                    .is_err()
                );
            }
        }
        assert_eq!(serde_cbor::to_vec(&world.state).unwrap(), before);
        assert_eq!(memory.used(), 0);
        assert_eq!(foreign.used(), 0);
    }
}

#[test]
fn replacing_large_base_mailbox_prepays_old_graph_before_ready() {
    let mut world = World::new();
    let pos = GeoPos::new(0, 0, 0);
    let mut cell = AgentCell::new(AgentState::new("base", pos), 0);
    for _ in 0..2048 {
        cell.mailbox.push_back(registered_event("base", pos));
    }
    world.state.agents.insert("base".into(), cell);
    let before = serde_cbor::to_vec(&world.state).unwrap();
    let memory = MemoryBudget::new(32 << 20, 0).unwrap();
    let mut io = quota();
    let mut staging =
        ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut rows = AgentRows::new(&world);
    stage_registration(&mut rows, "base", pos, &mut staging);
    drop(staging);
    let mut bounded = work();
    bounded.visits_remaining = 512;
    let mut ctx = ControlPageContext::new(&memory, &mut io, bounded, 1_000_000, || false).unwrap();
    assert!(
        PreparedAgentFields::prepare(rows, &AgentFieldAllocations::default(), &mut ctx).is_err()
    );
    assert!(ctx.is_poisoned());
    assert_eq!(serde_cbor::to_vec(&world.state).unwrap(), before);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}
