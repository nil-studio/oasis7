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
        self.decode_world_event_original_at_depth(bytes, max_owned_bytes, 0)
    }
    /// Read the original DATA at its actual nesting depth in a later consumer.
    /// All three phases share this context's remaining work. The relative
    /// depth allowance is scoped; it never changes the caller's depth policy.
    pub fn decode_world_event_original_at_depth(
        &mut self,
        bytes: &[u8],
        max_owned_bytes: usize,
        root_depth: usize,
    ) -> Result<OwnedWorldEvent> {
        self.run(|ctx| {
            if root_depth == 0 {
                return action_reader::decode_world_event_owned(bytes, ctx, max_owned_bytes)
                    .map(OwnedWorldEvent);
            }
            action_reader::qualify_allocations()?;
            let original = ctx
                .work
                .as_ref()
                .ok_or(ControlPageError::Poisoned)?
                .max_depth;
            let relative = original
                .checked_sub(root_depth)
                .ok_or(ValueTreeError::ResourceLimited("WorldEvent consumer depth"))?;
            ctx.work
                .as_mut()
                .ok_or(ControlPageError::Poisoned)?
                .max_depth = relative;
            // As with state_data_phase, restoration also covers an unwinding
            // caller cancellation hook; run retains the failure/panic latch.
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                action_reader::decode_world_event_owned(bytes, ctx, max_owned_bytes)
                    .map(OwnedWorldEvent)
            }));
            if let Some(work) = ctx.work.as_mut() {
                work.max_depth = original;
            }
            match result {
                Ok(result) => result,
                Err(panic) => std::panic::resume_unwind(panic),
            }
        })
    }
}
