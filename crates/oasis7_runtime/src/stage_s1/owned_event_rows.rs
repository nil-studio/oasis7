//! Financial custody of original event DATA, never replay/Ready authority.
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, ControlPageError, OwnedWorldEvent,
};
/// Only the actual Runtime producer may move the crate-private fields into its
/// unique World candidate after validating the original commit. No public path
/// adopts a naked Vec/reservation or detaches an event from its graph fee.
pub struct StageS1OwnedEventRows {
    pub(crate) events: Vec<crate::WorldEvent>,
    pub(crate) backing: MemoryReservation,
    pub(crate) graphs: MemoryReservation,
}
impl StageS1OwnedEventRows {
    pub fn new<C: FnMut() -> bool>(
        capacity: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, ControlPageError> {
        ctx.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let bytes = capacity
                .checked_mul(std::mem::size_of::<crate::WorldEvent>())
                .ok_or(ControlPageError::Invalid("original event backing size"))?;
            ctx.charge_work(1, bytes as u64)?;
            let backing = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
            let graphs = ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?;
            let events = Vec::with_capacity(capacity);
            if events.capacity() != capacity {
                return Err(ControlPageError::Invalid("original event Vec capacity"));
            }
            Ok(Self {
                events,
                backing,
                graphs,
            })
        })
    }
    pub fn push<C: FnMut() -> bool>(
        &mut self,
        event: OwnedWorldEvent,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), ControlPageError> {
        ctx.contribute(|ctx| {
            if !self.backing.uses_budget(ctx.memory_budget())
                || !self.graphs.uses_budget(ctx.memory_budget())
            {
                return Err(ControlPageError::Invalid("original event parent pool"));
            }
            ctx.charge_work(1, 2 * std::mem::size_of::<crate::WorldEvent>() as u64)?;
            event.append_into(&mut self.events, &mut self.graphs)
        })
    }
    pub fn as_slice(&self) -> &[crate::WorldEvent] {
        &self.events
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_formal_protocol::incremental_value::ValueIoBudget;
    use oasis7_proto::memory_budget::MemoryBudget;
    use oasis7_wasm_abi::CanonicalCborWorkV1;
    fn work() -> CanonicalCborWorkV1 {
        CanonicalCborWorkV1 {
            visits_remaining: 1_000_000,
            bytes_remaining: 128 << 20,
            max_depth: 64,
            max_map_keys: 4096,
            max_key_bytes: 1024,
        }
    }
    fn io() -> ValueIoBudget {
        ValueIoBudget {
            nodes_remaining: 0,
            read_bytes_remaining: 0,
            write_bytes_remaining: 0,
        }
    }
    fn original() -> crate::WorldEvent {
        let mut bodies:serde_json::Value=serde_json::from_str(include_str!("../../../oasis7_world_state/src/events/domain_event/serialization_fixtures/domain-event-all-variants-v1.json")).unwrap();
        let mut body = bodies.as_array_mut().unwrap().remove(0);
        body["data"]["actor_id"] = serde_json::json!("paid-actor");
        body["data"]["request_id"] = serde_json::json!("paid-request");
        body["data"]["command"]["data"]["organization_id"] = serde_json::json!("paid-organization");
        let body = serde_json::from_value(body).unwrap();
        crate::WorldEvent {
            id: 1,
            time: 1,
            caused_by: None,
            body: crate::WorldEventBody::Domain(body),
        }
    }
    #[test]
    fn actual_typed_event_graph_fee_moves_into_same_parent_carrier_and_refunds_after_rows() {
        let memory = MemoryBudget::new(32 << 20, 0).unwrap();
        let mut io = io();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
        let original = original();
        let raw = ctx.canonical_bytes(&original, 1 << 20).unwrap();
        let baseline = memory.used();
        let event = ctx.decode_world_event_original(&raw, 8 << 20).unwrap();
        let graph = memory.used() - baseline;
        let mut rows = StageS1OwnedEventRows::new(1, &mut ctx).unwrap();
        let held = memory.used();
        rows.push(event, &mut ctx).unwrap();
        assert_eq!(memory.used(), held);
        assert_eq!(rows.graphs.bytes(), graph);
        assert!(
            graph > std::mem::size_of::<crate::WorldEvent>(),
            "nonempty actual owned child graph"
        );
        assert_eq!(
            rows.backing.bytes(),
            std::mem::size_of::<crate::WorldEvent>()
        );
        assert_eq!(rows.as_slice(), &[original]);
        drop(rows);
        assert_eq!(memory.used(), baseline);
        drop(raw);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
    #[test]
    fn exact_backing_n_minus_one_fails_sticky_before_vec_and_n_retains_real_capacity() {
        let size = std::mem::size_of::<crate::WorldEvent>();
        for room in [size - 1, size] {
            let memory = MemoryBudget::new(1024 + room, 0).unwrap();
            let mut io = io();
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
            let result = StageS1OwnedEventRows::new(1, &mut ctx);
            if room == size {
                let rows = result.unwrap();
                assert_eq!(memory.used(), 1024 + size);
                drop(rows);
            } else {
                assert!(result.is_err());
                drop(result);
                assert!(ctx.is_poisoned());
            }
            assert_eq!(memory.used(), 1024);
            drop(ctx);
            assert_eq!(memory.used(), 0);
        }
    }
    #[test]
    fn foreign_typed_event_cannot_adopt_another_pool_graph_and_latches_context() {
        let memory = MemoryBudget::new(32 << 20, 0).unwrap();
        let other = MemoryBudget::new(32 << 20, 0).unwrap();
        let mut io = io();
        let mut other_io = super::tests::io();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
        let mut foreign =
            ControlPageContext::new(&other, &mut other_io, work(), 1000, || false).unwrap();
        let raw = foreign.canonical_bytes(&original(), 1 << 20).unwrap();
        let baseline = other.used();
        let event = foreign.decode_world_event_original(&raw, 8 << 20).unwrap();
        let mut rows = StageS1OwnedEventRows::new(1, &mut ctx).unwrap();
        let held = memory.used();
        assert!(rows.push(event, &mut ctx).is_err());
        assert!(ctx.is_poisoned());
        assert!(rows.as_slice().is_empty());
        assert_eq!(memory.used(), held);
        assert_eq!(other.used(), baseline);
        drop(rows);
        drop(ctx);
        drop(raw);
        drop(foreign);
        assert_eq!(memory.used(), 0);
        assert_eq!(other.used(), 0);
    }
    #[test]
    fn construction_work_n_minus_one_zero_and_cancel_refund_before_backing() {
        let size = std::mem::size_of::<crate::WorldEvent>() as u64;
        for (visits, bytes, cancelled, success) in [
            (0, size, false, false),
            (1, size - 1, false, false),
            (1, size, false, true),
            (1, size, true, false),
        ] {
            let memory = MemoryBudget::new(32 << 20, 0).unwrap();
            let mut io = io();
            let mut work = work();
            work.visits_remaining = visits;
            work.bytes_remaining = bytes;
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, work, 1000, || cancelled).unwrap();
            let baseline = memory.used();
            let result = StageS1OwnedEventRows::new(1, &mut ctx);
            if success {
                drop(result.unwrap());
                assert!(!ctx.is_poisoned());
            } else {
                assert!(result.is_err());
                drop(result);
                assert!(ctx.is_poisoned());
            }
            assert_eq!(memory.used(), baseline);
            drop(ctx);
            assert_eq!(memory.used(), 0);
        }
    }
    #[test]
    fn full_destination_rejects_actual_typed_graph_and_refunds_it_before_return() {
        let memory = MemoryBudget::new(32 << 20, 0).unwrap();
        let mut io = io();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
        let raw = ctx.canonical_bytes(&original(), 1 << 20).unwrap();
        let mut rows = StageS1OwnedEventRows::new(0, &mut ctx).unwrap();
        let baseline = memory.used();
        let event = ctx.decode_world_event_original(&raw, 8 << 20).unwrap();
        assert!(memory.used() > baseline);
        assert!(rows.push(event, &mut ctx).is_err());
        assert!(ctx.is_poisoned());
        assert!(rows.as_slice().is_empty());
        assert_eq!(rows.graphs.bytes(), 0);
        assert_eq!(memory.used(), baseline);
        drop(rows);
        drop(raw);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}
