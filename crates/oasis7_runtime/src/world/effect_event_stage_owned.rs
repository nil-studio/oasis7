//! Final ownership conversion of already-funded, original command events.
use super::*;
use crate::world::capability_authorization_command_stage::IndexedCommandParts;
use crate::world::step_staged_clock::TickClockDelta;

pub(super) fn authorization_allocation<C: FnMut() -> bool>(
    event: &crate::CapabilityAuthorizationEvent,
    ctx: &mut ControlPageContext<'_, C>,
) -> StageResult<usize> {
    crate::world::paged_actions::commands::authorization::retained_command_event_allocation(
        event, ctx,
    )
}

/// The indexed command field owner detaches the exact funded original vector
/// for the journal and any pre-durability consumer of the full batch. The fee
/// travels with the vector and its children until the next owner funds them.
pub(in crate::world) struct StageOwnedEvents {
    events: Vec<WorldEvent>,
    fee: MemoryReservation,
    parent: Option<EffectEventParent>,
}
impl StageOwnedEvents {
    /// Move the actual producer's values and already-held fee together.
    pub(in crate::world) fn from_prepared(events: Vec<WorldEvent>, fee: MemoryReservation) -> Self {
        Self {
            events,
            fee,
            parent: None,
        }
    }
    pub(in crate::world) fn detach_indexed<C: FnMut() -> bool>(
        parts: &mut IndexedCommandParts,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> StageResult<Option<Self>> {
        let fee = ctx.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            if !parts.fee.uses_budget(ctx.memory_budget()) {
                return Err(StageError::Invalid("indexed event pool"));
            }
            if parts.events.is_empty() {
                return Ok(None);
            }
            let vector_bytes = mul(parts.events.capacity(), size_of::<WorldEvent>())?;
            parts
                .event_fee
                .as_ref()
                .filter(|fee| fee.uses_budget(ctx.memory_budget()) && fee.bytes() == vector_bytes)
                .ok_or(StageError::Invalid("indexed event vector fee"))?;
            let children = parts.events.iter().try_fold(0usize, |bytes, event| {
                ctx.charge_work(1, 0)?;
                add(bytes, retained_tick_event_children(event, ctx)?)
            })?;
            add(vector_bytes, children)?;
            Ok(Some(
                ctx.memory_budget()
                    .reserve(children, MemoryClass::Ordinary)?,
            ))
        })?;
        let Some(mut fee) = fee else {
            return Ok(None);
        };
        // The source aggregate still pays other command children such as
        // Actor and routing. Keep it there while independently funding
        // the original events. Move the already paid Vec after the last
        // cancellation check and after validating the two reservations.
        let mut vector_fee = parts
            .event_fee
            .take()
            .expect("checked indexed event vector");
        fee.merge(&mut vector_fee)
            .expect("checked indexed event fees");
        Ok(Some(Self {
            events: std::mem::take(&mut parts.events),
            fee,
            parent: Some(parts.event_parent),
        }))
    }

    pub(in crate::world) fn events(&self) -> &[WorldEvent] {
        &self.events
    }
}
enum AdoptedEventClock {
    Effects,
    Ordinary(TickClockDelta),
    Authority,
}

impl EffectEventStage {
    /// Re-fund each retained row before retiring its original aggregate. No
    /// event is cloned, numbered, signed or applied to World by this conversion.
    /// Empty frames bypass this method and do not manufacture an event or TC.
    pub(in crate::world) fn from_owned<C: FnMut() -> bool>(
        world: &World,
        original: StageOwnedEvents,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> StageResult<Self> {
        Self::adopt(world, AdoptedEventClock::Effects, original, ctx)
    }

    // dark: #8600
    #[allow(dead_code)]
    pub(in crate::world) fn from_owned_next_tick<C: FnMut() -> bool>(
        world: &World,
        clock: TickClockDelta,
        original: StageOwnedEvents,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> StageResult<Self> {
        Self::adopt(world, AdoptedEventClock::Ordinary(clock), original, ctx)
    }

    /// Re-fund exact-parent signed session events at unchanged WorldTime.
    pub(in crate::world) fn from_owned_authority<C: FnMut() -> bool>(
        world: &World,
        original: StageOwnedEvents,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> StageResult<Self> {
        Self::adopt(world, AdoptedEventClock::Authority, original, ctx)
    }

    fn adopt<C: FnMut() -> bool>(
        world: &World,
        clock: AdoptedEventClock,
        mut original: StageOwnedEvents,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> StageResult<Self> {
        ctx.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            if !original.fee.uses_budget(ctx.memory_budget()) {
                return Err(StageError::Invalid("owned event pool"));
            }
            let typed = !matches!(clock, AdoptedEventClock::Effects);
            let event_time = match clock {
                AdoptedEventClock::Ordinary(clock) => {
                    if clock.time() != TickClockDelta::ordinary_after(world.state.time).time() {
                        return Err(StageError::Invalid("owned event candidate clock"));
                    }
                    clock.time()
                }
                AdoptedEventClock::Effects | AdoptedEventClock::Authority => world.state.time,
            };
            if typed && original.parent != Some(EffectEventParent::of(world)) {
                return Err(StageError::Invalid("owned event retained parent"));
            }
            ctx.charge_work(original.events.len() as u64 + 1, 0)?;
            let (mut next, mut era) = (world.next_event_id, world.next_event_id_era);
            for event in &original.events {
                ctx.charge_work(1, 0)?;
                if matches!(clock, AdoptedEventClock::Authority)
                    && (event.caused_by.is_some()
                        || !matches!(
                            event.body,
                            WorldEventBody::CapabilityAuthorization(
                                crate::CapabilityAuthorizationEvent::SessionDelegationRegistered { .. }
                                    | crate::CapabilityAuthorizationEvent::SessionDelegationRevoked { .. }
                            )
                        ))
                {
                    return Err(StageError::Invalid("owned authority event kind"));
                }
                let (expected, successor, successor_era) = World::preview_next_event_id(next, era);
                if event.id != expected || event.time != event_time {
                    return Err(StageError::Invalid("owned event prefix"));
                }
                next = successor;
                era = successor_era;
            }
            let mut stage = Self::new_command_at(world, event_time, ctx, original.events.len())?;
            if stage.events.capacity() > original.events.len() {
                return Err(StageError::Invalid("owned event carrier capacity"));
            }
            // Drain keeps the complete source carrier alive. On Err/panic,
            // Drain destroys the remaining values, then the source Vec dies,
            // and only then does its aggregate fee retire. Adopted rows keep
            // their independent fees in the destination, with value first.
            for event in original.events.drain(..) {
                let bytes = if typed {
                    retained_tick_event_children(&event, ctx)?
                } else {
                    memory::event_with_capacity::<true, _>(
                        &event.body,
                        &event.caused_by,
                        &mut Admission { ctx },
                    )?
                };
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

// The destination vectors already pay the inline WorldEvent. Use the shared
// native graph walker for every actual Tick variant and retain its owned children.
fn retained_tick_event_children<C: FnMut() -> bool>(
    event: &WorldEvent,
    ctx: &mut ControlPageContext<'_, C>,
) -> StageResult<usize> {
    ctx.tick_event_retained_allocation(event)?
        .checked_sub(size_of::<WorldEvent>())
        .ok_or(StageError::Invalid("owned tick event backing"))
}
