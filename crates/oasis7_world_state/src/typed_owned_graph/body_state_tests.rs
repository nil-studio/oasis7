use super::*;
use crate::agent_state::{BodySlotType, CargoEntityEntry, CargoEntityKind};
use oasis7_formal_protocol::incremental_value::{ValueIoBudget, ValueTreeError};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};

fn work() -> CanonicalCborWorkV1 {
    work_with_depth(64)
}

fn work_with_depth(max_depth: usize) -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 100_000,
        bytes_remaining: 1 << 20,
        max_depth,
        max_map_keys: 1024,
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

fn source() -> AgentBodyState {
    AgentBodyState {
        frame_kind: "frame-α".into(),
        slot_capacity: 7,
        slots: vec![BodyModuleSlot {
            slot_id: "slot-existing".into(),
            slot_type: BodySlotType::Sensor,
            installed_module: Some("sensor.module".into()),
            locked: true,
        }],
        expansion_level: 2,
        cargo_entries: vec![
            CargoEntityEntry {
                entity_id: "interface-α".into(),
                entity_kind: CargoEntityKind::InterfaceModuleItem,
                quantity: 1,
                size_per_unit: 3,
            },
            // The original reducer removes all depleted rows with this id,
            // even when a duplicate row has another kind.
            CargoEntityEntry {
                entity_id: "interface-α".into(),
                entity_kind: CargoEntityKind::Mineral,
                quantity: 0,
                size_per_unit: 9,
            },
            CargoEntityEntry {
                entity_id: "unrelated".into(),
                entity_kind: CargoEntityKind::ModuleItem,
                quantity: 2,
                size_per_unit: 4,
            },
        ],
    }
}

fn expanded_event(slot_id: &str) -> crate::events::DomainEvent {
    crate::events::DomainEvent::BodyInterfaceExpanded {
        agent_id: "agent-a".into(),
        slot_capacity: 8,
        expansion_level: 3,
        consumed_item_id: "interface-α".into(),
        new_slot_id: slot_id.into(),
        slot_type: BodySlotType::Universal,
    }
}

/// Independent oracle for the pre-existing reducer branch: call the original
/// consume helper, then apply its original scalar and first-missing-slot rules.
fn hot_reducer_oracle<'event>(
    mut state: AgentBodyState,
    event: &'event crate::events::DomainEvent,
) -> std::result::Result<AgentBodyState, InterfaceConsumptionFailure<'event>> {
    let crate::events::DomainEvent::BodyInterfaceExpanded {
        slot_capacity,
        expansion_level,
        consumed_item_id,
        new_slot_id,
        slot_type,
        ..
    } = event
    else {
        panic!("oracle only accepts BodyInterfaceExpanded")
    };
    match state.consume_interface_module_item_with_work(consumed_item_id, |_, _| {
        Ok::<(), core::convert::Infallible>(())
    }) {
        Ok(Ok(())) => {}
        Ok(Err(failure)) => return Err(failure),
        Err(never) => match never {},
    }
    state.slot_capacity = *slot_capacity;
    state.expansion_level = *expansion_level;
    if !state.slots.iter().any(|slot| slot.slot_id == *new_slot_id) {
        state.slots.push(BodyModuleSlot {
            slot_id: new_slot_id.clone(),
            slot_type: *slot_type,
            installed_module: None,
            locked: false,
        });
    }
    Ok(state)
}

fn physical_bytes(value: &AgentBodyState) -> usize {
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

#[test]
fn expanded_candidate_matches_hot_reducer_and_funds_retained_graph() {
    let source = source();
    let event = expanded_event("slot-new");
    let expected = hot_reducer_oracle(source.clone(), &event).unwrap();
    let clone_peak = physical_bytes(&source.clone());
    let new_slots_peak = (source.slots.len() + 1) * size_of::<BodyModuleSlot>()
        + source
            .slots
            .iter()
            .map(|slot| slot.slot_id.len() + slot.installed_module.as_ref().map_or(0, String::len))
            .sum::<usize>()
        + "slot-new".len();

    let memory = MemoryBudget::new(1024 + clone_peak + new_slots_peak, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let actual = ctx
        .prepare_tick_body_interface_expansion(&source, &event, clone_peak + new_slots_peak)
        .unwrap()
        .unwrap();

    assert_eq!(actual.value(), &expected);
    assert_eq!(actual.value().slots.len(), 2);
    assert!(actual.uses_budget(&memory));
    assert_eq!(actual.fee.bytes(), physical_bytes(actual.value()));
    assert_eq!(memory.used(), 1024 + actual.fee.bytes());

    drop(ctx);
    assert_eq!(memory.used(), actual.fee.bytes());
    drop(actual);
    assert_eq!(memory.used(), 0);
}

#[test]
fn expansion_replacement_reserve_exact_n_and_n_minus_one() {
    let source = AgentBodyState {
        frame_kind: "f".into(),
        slot_capacity: 1,
        slots: Vec::new(),
        expansion_level: 0,
        cargo_entries: vec![CargoEntityEntry {
            entity_id: "item".into(),
            entity_kind: CargoEntityKind::InterfaceModuleItem,
            quantity: 1,
            size_per_unit: 1,
        }],
    };
    let event = crate::events::DomainEvent::BodyInterfaceExpanded {
        agent_id: "agent-a".into(),
        slot_capacity: 2,
        expansion_level: 1,
        consumed_item_id: "item".into(),
        new_slot_id: "slot-2".into(),
        slot_type: BodySlotType::Power,
    };
    let clone_bytes = physical_bytes(&source.clone());
    let peak = clone_bytes - "item".len() + size_of::<BodyModuleSlot>() + "slot-2".len();

    for available in [peak - 1, peak] {
        let memory = MemoryBudget::new(1024 + available, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        let baseline = memory.used();
        let result = ctx.prepare_tick_body_interface_expansion(&source, &event, peak);
        if available < peak {
            assert!(matches!(
                result,
                Err(ControlPageError::Value(ValueTreeError::Memory(_)))
            ));
            assert!(ctx.is_poisoned());
            assert_eq!(memory.used(), baseline);
        } else {
            let owned = result.unwrap().unwrap();
            assert_eq!(owned.value().slots.len(), 1);
            assert_eq!(owned.fee.bytes(), physical_bytes(owned.value()));
            assert_eq!(memory.used(), baseline + owned.fee.bytes());
            drop(ctx);
            assert_eq!(memory.used(), owned.fee.bytes());
            drop(owned);
            assert_eq!(memory.used(), 0);
        }
    }
}

#[test]
fn body_state_graph_at_its_real_depth_three_limit_is_accepted() {
    let source = AgentBodyState {
        frame_kind: "f".into(),
        slot_capacity: 1,
        slots: Vec::new(),
        expansion_level: 0,
        cargo_entries: vec![CargoEntityEntry {
            entity_id: "item".into(),
            entity_kind: CargoEntityKind::InterfaceModuleItem,
            quantity: 1,
            size_per_unit: 1,
        }],
    };
    let event = crate::events::DomainEvent::BodyInterfaceExpanded {
        agent_id: "agent-a".into(),
        slot_capacity: 2,
        expansion_level: 1,
        consumed_item_id: "item".into(),
        new_slot_id: "slot-2".into(),
        slot_type: BodySlotType::Power,
    };
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx =
        ControlPageContext::new(&memory, &mut io, work_with_depth(3), 100_000, || false).unwrap();

    let result = ctx.prepare_tick_body_interface_expansion(&source, &event, 1 << 19);
    assert!(result.is_ok());
    let owned = result.unwrap().unwrap();
    assert_eq!(owned.value().slots.len(), 1);
}

#[test]
fn already_present_slot_does_not_push_but_still_consumes_and_updates_scalars() {
    let mut source = source();
    source.slots[0].slot_id = "slot-kept".into();
    let event = expanded_event("slot-kept");
    let expected = hot_reducer_oracle(source.clone(), &event).unwrap();
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();

    let actual = ctx
        .prepare_tick_body_interface_expansion(&source, &event, 1 << 19)
        .unwrap()
        .unwrap();
    assert_eq!(actual.value(), &expected);
    assert_eq!(actual.value().slots.len(), source.slots.len());
    assert_eq!(actual.value().slot_capacity, 8);
    assert_eq!(actual.value().expansion_level, 3);
}

#[test]
fn typed_business_failures_preserve_original_item_id_and_leave_context_usable() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let baseline = memory.used();
    let missing = crate::events::DomainEvent::BodyInterfaceExpanded {
        agent_id: "agent-a".into(),
        slot_capacity: 8,
        expansion_level: 3,
        consumed_item_id: "missing-item".into(),
        new_slot_id: "slot-new".into(),
        slot_type: BodySlotType::Universal,
    };
    let outcome = ctx
        .prepare_tick_body_interface_expansion(&source(), &missing, 1 << 19)
        .unwrap();
    assert!(matches!(
        outcome,
        Err(InterfaceConsumptionFailure::NotFound {
            item_id: "missing-item"
        })
    ));
    assert!(!ctx.is_poisoned());
    assert_eq!(memory.used(), baseline);

    let mut depleted_source = source();
    depleted_source.cargo_entries[0].quantity = 0;
    let depleted_event = expanded_event("slot-new");
    let depleted = ctx
        .prepare_tick_body_interface_expansion(&depleted_source, &depleted_event, 1 << 19)
        .unwrap();
    assert!(matches!(
        depleted,
        Err(InterfaceConsumptionFailure::Depleted {
            item_id: "interface-α",
            quantity: 0
        })
    ));
    assert!(!ctx.is_poisoned());
    assert_eq!(memory.used(), baseline);
}

#[test]
fn clone_reserves_before_copy_and_install_requires_an_empty_same_pool_slot() {
    let source = source();
    let expected_bytes = physical_bytes(&source.clone());
    for available in [expected_bytes - 1, expected_bytes] {
        let memory = MemoryBudget::new(1024 + available, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        let result = ctx.clone_tick_body_state_graph(&source, expected_bytes);
        if available < expected_bytes {
            assert!(matches!(
                result,
                Err(ControlPageError::Value(ValueTreeError::Memory(_)))
            ));
            assert!(ctx.is_poisoned());
            assert_eq!(memory.used(), 1024);
            continue;
        }
        let owned = result.unwrap();
        assert_eq!(owned.value(), &source);
        assert_eq!(owned.fee.bytes(), expected_bytes);
        let mut aggregate = memory.reserve(0, MemoryClass::Ordinary).unwrap();
        let mut slot = None;
        owned.prepare_into_slot(&mut slot, &mut aggregate).unwrap();
        assert_eq!(slot.as_ref(), Some(&source));
        assert_eq!(aggregate.bytes(), expected_bytes);
        drop(ctx);
        assert_eq!(memory.used(), expected_bytes);
        drop(slot);
        drop(aggregate);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn install_rejects_foreign_pool_and_nonempty_slot_without_mutation() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let foreign = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let owned = ctx.clone_tick_body_state_graph(&source(), 1 << 19).unwrap();
    let mut foreign_aggregate = foreign.reserve(0, MemoryClass::Ordinary).unwrap();
    let mut empty = None;
    assert!(
        owned
            .prepare_into_slot(&mut empty, &mut foreign_aggregate)
            .is_err()
    );
    assert!(empty.is_none());
    assert_eq!(memory.used(), 1024);

    let owned = ctx.clone_tick_body_state_graph(&source(), 1 << 19).unwrap();
    let mut aggregate = memory.reserve(0, MemoryClass::Ordinary).unwrap();
    let original_slot = source();
    let mut occupied = Some(original_slot.clone());
    assert!(
        owned
            .prepare_into_slot(&mut occupied, &mut aggregate)
            .is_err()
    );
    assert_eq!(occupied, Some(original_slot));
    assert_eq!(aggregate.bytes(), 0);
    assert_eq!(memory.used(), 1024);
}

#[test]
fn exhausted_work_and_cancellation_discard_the_private_candidate() {
    for cancelled in [false, true] {
        let source = source();
        let event = expanded_event("slot-new");
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let mut limited_work = work();
        if !cancelled {
            limited_work.visits_remaining = 1;
        }
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, limited_work, 100_000, || cancelled).unwrap();
        let baseline = memory.used();
        assert!(
            ctx.prepare_tick_body_interface_expansion(&source, &event, 1 << 19)
                .is_err()
        );
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), baseline);
    }
}

#[test]
fn drop_source_visits_real_retained_graph_without_minting_a_fee() {
    let source = source();
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let before = memory.used();
    ctx.visit_tick_body_state_drop_source(&source, 3).unwrap();
    assert_eq!(memory.used(), before);
}
