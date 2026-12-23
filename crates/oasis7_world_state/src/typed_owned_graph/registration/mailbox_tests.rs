use super::*;
use crate::events::DomainEvent;

fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 100_000,
        bytes_remaining: 1 << 20,
        max_depth: 64,
        max_map_keys: 64,
        max_key_bytes: 1 << 16,
    }
}
fn quota() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 100_000,
        read_bytes_remaining: 1 << 20,
        write_bytes_remaining: 1 << 20,
    }
}
fn pos() -> oasis7_agent_api::world_action::GeoPos {
    oasis7_agent_api::world_action::GeoPos {
        x_cm: 1,
        y_cm: 2,
        z_cm: 3,
    }
}
fn source() -> DomainEvent {
    DomainEvent::ActionAccepted {
        action_id: 11,
        action_kind: "move".into(),
        actor_id: "actor".into(),
        eta_ticks: 0,
        notes: vec!["accepted".into()],
    }
}
fn event_bytes() -> usize {
    size_of::<DomainEvent>() + 4 + 5 + size_of::<String>() + 8
}
fn cell(ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>) -> OwnedRegisteredAgent {
    ctx.construct_registered_agent("actor", pos(), 7, 1 << 19)
        .unwrap()
}
#[test]
fn domain_clone_zero_n_minus_one_n_and_source_capacity() {
    let n = event_bytes();
    for available in [0, n - 1, n] {
        let memory = MemoryBudget::new(1024 + available, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        let mut original = source();
        if let DomainEvent::ActionAccepted {
            actor_id, notes, ..
        } = &mut original
        {
            actor_id.reserve(1000);
            notes.reserve(100);
        }
        let result = ctx.clone_tick_domain_event_graph(&original, n);
        if available < n {
            assert_mailbox_registration_err(&result, "result");
            assert!(ctx.is_poisoned());
            assert_eq!(memory.used(), 1024);
        } else {
            let owned = result.unwrap();
            assert_eq!(owned.value(), &source());
            drop(original);
            drop(ctx);
            assert_eq!(memory.used(), n);
            drop(owned);
            assert_eq!(memory.used(), 0);
        }
    }
}
#[test]
fn mailbox_growth_replaces_buffer_fee_and_preserves_order_after_context_drop() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let mut owned = cell(&mut ctx);
    let base = memory.used();
    for index in 0..5 {
        let event = ctx
            .clone_tick_domain_event_graph(&source(), event_bytes())
            .unwrap();
        owned.append_mailbox(&mut ctx, event, 1 << 19).unwrap();
        assert_eq!(owned.cell().mailbox.len(), index + 1);
        assert_eq!(
            memory.used(),
            base + (index + 1) * event_bytes()
                + owned.cell().mailbox.capacity() * size_of::<DomainEvent>()
        );
        assert!(owned.cell().mailbox.iter().all(|event| event == &source()));
    }
    drop(ctx);
    assert_eq!(
        memory.used(),
        base - 1024
            + 5 * event_bytes()
            + owned.cell().mailbox.capacity() * size_of::<DomainEvent>()
    );
    drop(owned);
    assert_eq!(memory.used(), 0);
}
#[test]
fn mailbox_zero_and_short_backing_reject_before_mutation_and_release_event() {
    for allowance in [0, size_of::<DomainEvent>() - 1] {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        let mut owned = cell(&mut ctx);
        let before = memory.used();
        let event = ctx
            .clone_tick_domain_event_graph(&source(), event_bytes())
            .unwrap();
        assert_mailbox_registration_err(
            &owned.append_mailbox(&mut ctx, event, allowance),
            "owned.append_mailbox(&mut ctx, event, allowance)",
        );
        assert!(ctx.is_poisoned());
        assert!(owned.cell().mailbox.is_empty());
        assert_eq!(owned.cell().mailbox.capacity(), 0);
        assert_eq!(memory.used(), before);
    }
}
#[test]
fn mailbox_foreign_context_rejects_and_prepared_slot_requires_real_same_pool() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let foreign = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let mut other_io = quota();
    let mut other =
        ControlPageContext::new(&foreign, &mut other_io, work(), 100_000, || false).unwrap();
    let mut owned = cell(&mut ctx);
    let event = other
        .clone_tick_domain_event_graph(&source(), event_bytes())
        .unwrap();
    assert_mailbox_registration_err(
        &owned.append_mailbox(&mut ctx, event, 1 << 19),
        "owned.append_mailbox(&mut ctx, event, 1 << 19)",
    );
    assert!(owned.cell().mailbox.is_empty());
    assert_eq!(foreign.used(), 1024);
    let mut slot =
        crate::agent_cell::AgentCell::new(crate::agent_state::AgentState::new("slot", pos()), 0);
    let mut aggregate = foreign.reserve(0, MemoryClass::Ordinary).unwrap();
    assert_mailbox_registration_err(
        &owned.prepare_into_slot(&mut slot, &mut aggregate),
        "owned.prepare_into_slot(&mut slot, &mut aggregate)",
    );
    assert_eq!(slot.state.agent_id, "slot");
    assert_eq!(memory.used(), 1024);
    assert_eq!(aggregate.bytes(), 0);
}
#[test]
fn prepared_slot_moves_cell_and_mailbox_with_all_fees_and_unwind_drops_values_first() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let before = memory.used();
    assert_mailbox_registration_err(
        &std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // Declare aggregate first so the prepared slot drops before its fee.
            let mut aggregate = memory.reserve(0, MemoryClass::Ordinary).unwrap();
            let mut slot = crate::agent_cell::AgentCell::new(
                crate::agent_state::AgentState::new("slot", pos()),
                0,
            );
            let mut owned = cell(&mut ctx);
            let event = ctx
                .clone_tick_domain_event_graph(&source(), event_bytes())
                .unwrap();
            owned.append_mailbox(&mut ctx, event, 1 << 19).unwrap();
            let charged = memory.used();
            owned.prepare_into_slot(&mut slot, &mut aggregate).unwrap();
            assert_eq!(memory.used(), charged);
            assert_eq!(aggregate.bytes(), charged - before);
            assert_eq!(slot.state.agent_id, "actor");
            assert_eq!(slot.mailbox.front(), Some(&source()));
            panic!("drop prepared slot before aggregate");
        })),
        "std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| { // Declare...",
    );
    assert_eq!(memory.used(), before);
}

#[test]
fn mailbox_real_pool_zero_n_minus_one_n_and_cancellation() {
    let n = size_of::<DomainEvent>();
    for available in [0, n - 1, n] {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let cancelled = std::rc::Rc::new(std::cell::Cell::new(false));
        let flag = cancelled.clone();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 100_000, move || flag.get()).unwrap();
        let mut owned = cell(&mut ctx);
        let event = ctx
            .clone_tick_domain_event_graph(&source(), event_bytes())
            .unwrap();
        let blocker = memory
            .reserve((1 << 20) - memory.used() - available, MemoryClass::Ordinary)
            .unwrap();
        let before = memory.used();
        let result = owned.append_mailbox(&mut ctx, event, n);
        if available < n {
            assert_mailbox_registration_err(&result, "result");
            assert!(ctx.is_poisoned());
            assert!(owned.cell().mailbox.is_empty());
            assert_eq!(owned.cell().mailbox.capacity(), 0);
            assert_eq!(memory.used(), before - event_bytes());
        } else {
            result.unwrap();
            assert_eq!(owned.cell().mailbox.front(), Some(&source()));
            assert_eq!(memory.used(), before + n);
            drop(blocker);
            let event = ctx
                .clone_tick_domain_event_graph(&source(), event_bytes())
                .unwrap();
            let before = memory.used();
            cancelled.set(true);
            assert_mailbox_registration_err(
                &owned.append_mailbox(&mut ctx, event, 1 << 19),
                "owned.append_mailbox(&mut ctx, event, 1 << 19)",
            );
            assert!(ctx.is_poisoned());
            assert_eq!(owned.cell().mailbox.len(), 1);
            assert_eq!(memory.used(), before - event_bytes());
        }
    }
}

#[test]
fn preallocated_mailbox_keeps_graph_funding_after_context_drop() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let owned = ctx
        .clone_tick_domain_event_graph(&source(), event_bytes())
        .unwrap();
    let event_backing = memory
        .reserve(size_of::<DomainEvent>(), MemoryClass::Ordinary)
        .unwrap();
    let ledger_backing = memory
        .reserve(size_of::<MemoryReservation>(), MemoryClass::Ordinary)
        .unwrap();
    let mut events = std::collections::VecDeque::with_capacity(1);
    let mut fees = Vec::with_capacity(1);
    owned
        .append_into_preallocated(
            &mut events,
            &mut fees,
            &event_backing,
            &ledger_backing,
            &mut ctx,
        )
        .unwrap();
    assert_eq!(events.front(), Some(&source()));
    drop(ctx);
    assert_eq!(
        memory.used(),
        event_bytes() + event_backing.bytes() + ledger_backing.bytes()
    );
    drop(events);
    drop(fees);
    assert_eq!(
        memory.used(),
        event_backing.bytes() + ledger_backing.bytes()
    );
}

fn assert_mailbox_registration_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
