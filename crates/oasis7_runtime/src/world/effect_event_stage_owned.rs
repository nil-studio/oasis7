//! Final ownership conversion of already-funded, original command events.
use super::*;
const RETAINED_EVENT_CAPACITY: bool = true;
#[path = "paged_command_event_memory.rs"]
mod authorization;

pub(super) fn authorization_allocation<C: FnMut() -> bool>(
    event: &crate::CapabilityAuthorizationEvent,
    ctx: &mut ControlPageContext<'_, C>,
) -> StageResult<usize> {
    authorization::command_event_allocation(event, ctx)
}

/// The only production constructor is ReadyCommandFields::prepare, after it
/// separately funds all persistent fields. The aggregate still pays the source
/// events and their old Vec, including excess capacity, until both are dropped.
/// This carrier does not admit an external or previously unfunded graph.
pub(in crate::world) struct StageOwnedEvents {
    events: Vec<WorldEvent>,
    fee: MemoryReservation,
}
impl StageOwnedEvents {
    /// Move the actual producer's values and already-held fee together.
    pub(in crate::world) fn from_prepared(events: Vec<WorldEvent>, fee: MemoryReservation) -> Self {
        Self { events, fee }
    }
    pub(in crate::world) fn events(&self) -> &[WorldEvent] {
        &self.events
    }
}
impl EffectEventStage {
    /// Re-fund each retained row before retiring its original aggregate. No
    /// event is cloned, numbered, signed or applied to World by this conversion.
    /// Empty frames bypass this method and do not manufacture an event or TC.
    pub(in crate::world) fn from_owned<C: FnMut() -> bool>(
        world: &World,
        mut original: StageOwnedEvents,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> StageResult<Self> {
        ctx.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            if !original.fee.uses_budget(ctx.memory_budget()) {
                return Err(StageError::Invalid("owned event pool"));
            }
            ctx.charge_work(original.events.len() as u64 + 1, 0)?;
            let (mut next, mut era) = (world.next_event_id, world.next_event_id_era);
            for event in &original.events {
                ctx.charge_work(1, 0)?;
                let (expected, successor, successor_era) = World::preview_next_event_id(next, era);
                if event.id != expected || event.time != world.state.time {
                    return Err(StageError::Invalid("owned event prefix"));
                }
                next = successor;
                era = successor_era;
            }
            let mut stage = Self::new_command(world, ctx, original.events.len())?;
            if stage.events.capacity() > original.events.len() {
                return Err(StageError::Invalid("owned event carrier capacity"));
            }
            // Drain keeps the complete source carrier alive. On Err/panic,
            // Drain destroys the remaining values, then the source Vec dies,
            // and only then does its aggregate fee retire. Adopted rows keep
            // their independent fees in the destination, with value first.
            for event in original.events.drain(..) {
                let bytes = memory::event_with_capacity::<true, _>(
                    &event.body,
                    &event.caused_by,
                    &mut Admission { ctx },
                )?;
                let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
                stage.events.push(PaidEvent {
                    value: Some(event),
                    fee: Some(fee),
                });
            }
            stage.next = next;
            stage.era = era;
            drop(original);
            Ok(stage)
        })
    }
}
