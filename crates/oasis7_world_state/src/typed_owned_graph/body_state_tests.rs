use super::*;
use crate::agent_state::{BodyModuleSlot, BodySlotType, CargoEntityEntry, CargoEntityKind};
use oasis7_formal_protocol::incremental_value::{ValueIoBudget, ValueTreeError};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};

fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 100_000,
        bytes_remaining: 1 << 20,
        max_depth: 64,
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
fn exhausted_work_cannot_clone_a_body_state() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut limits = work();
    limits.visits_remaining = 1;
    let mut ctx = ControlPageContext::new(&memory, &mut io, limits, 100_000, || false).unwrap();
    let baseline = memory.used();
    assert!(ctx.clone_tick_body_state_graph(&source(), 1 << 19).is_err());
    assert!(ctx.is_poisoned());
    assert_eq!(memory.used(), baseline);
}
