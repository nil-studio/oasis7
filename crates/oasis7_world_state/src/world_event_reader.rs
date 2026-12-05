//! Budget-owned existing WorldEvent DATA; no execution or replay authority.
use super::*;

/// A move-only decoded event whose children retain their original reservation.
/// Only validated canonical DATA is accepted by this reader. A caller adapting
/// a Journal DTO must encode it on the same context before decoding; this is
/// distinct from accepting a production WAL's JSON or raw serde-CBOR wire.
pub struct OwnedWorldEvent(action_reader::PaidAction<crate::world_event::WorldEvent>);
impl OwnedWorldEvent {
    pub fn value(&self) -> &crate::world_event::WorldEvent {
        self.0.value()
    }

    /// Move into a preallocated journal and transfer this row's graph fee.
    /// The caller must separately admit the Vec backing, keep the row fee until
    /// this event is removed, and drop the event before retiring that fee.
    /// A full Vec or foreign pool fails before moving the event.
    pub fn append_into(
        self,
        events: &mut Vec<crate::world_event::WorldEvent>,
        row_fee: &mut MemoryReservation,
    ) -> Result<()> {
        self.0.append(events, row_fee)
    }
}
impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    pub fn decode_world_event_original(
        &mut self,
        bytes: &[u8],
        max_owned_bytes: usize,
    ) -> Result<OwnedWorldEvent> {
        self.run(|ctx| {
            action_reader::decode_world_event_owned(bytes, ctx, max_owned_bytes)
                .map(OwnedWorldEvent)
        })
    }
}
