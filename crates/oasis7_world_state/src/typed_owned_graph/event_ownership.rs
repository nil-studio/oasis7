//! Paid WorldEvent and EffectIntent construction for the future Runtime consumer.
use super::*;
use crate::effect::EffectIntent;
use crate::events::CausedBy;
use crate::world_event::WorldEvent;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryReservation, ReservedValue};

/// Event metadata from the Runtime allocator. Construction grants no dispatch authority.
#[derive(Clone, Copy)]
pub struct TickEventMeta<'a> {
    pub id: u64,
    pub time: u64,
    pub caused_by: Option<&'a CausedBy>,
}

/// The event drops before its graph reservation, including during unwinding.
pub struct OwnedTickEvent {
    pub(super) value: Option<WorldEvent>,
    pub(super) fee: MemoryReservation,
}

impl OwnedTickEvent {
    pub fn value(&self) -> &WorldEvent {
        self.value.as_ref().expect("owned tick event")
    }

    pub fn uses_budget(&self, budget: &MemoryBudget) -> bool {
        self.fee.uses_budget(budget)
    }

    /// Transfer the event into an already funded and preallocated candidate.
    pub fn append_into(
        mut self,
        events: &mut Vec<WorldEvent>,
        aggregate: &mut MemoryReservation,
    ) -> Result<()> {
        if events.len() == events.capacity() {
            return Err(overflow());
        }
        aggregate
            .merge(&mut self.fee)
            .map_err(ControlPageError::Invalid)?;
        events.push(self.value.take().expect("owned tick event"));
        Ok(())
    }
}

/// An owned copy of the complete intent graph and its allocation reservation.
pub struct OwnedTickEffectIntent(ReservedValue<EffectIntent>);

impl OwnedTickEffectIntent {
    pub fn intent(&self) -> &EffectIntent {
        &self.0
    }
}

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    pub fn clone_tick_event_graph(
        &mut self,
        source: &WorldEvent,
        maximum: usize,
    ) -> Result<OwnedTickEvent> {
        self.run(|ctx| {
            let bytes = measure_event::<false>(ctx, source)?;
            let fee = reserve(ctx, bytes, maximum)?;
            Ok(OwnedTickEvent {
                value: Some(source.clone()),
                fee,
            })
        })
    }

    /// Measure the existing event, including allocation capacity retained by its source.
    pub fn tick_event_retained_allocation(&mut self, source: &WorldEvent) -> Result<usize> {
        self.run(|ctx| measure_event::<true>(ctx, source))
    }

    pub fn construct_tick_event_parts(
        &mut self,
        meta: TickEventMeta<'_>,
        body: WorldEventBodyParts<'_>,
        maximum: usize,
    ) -> Result<OwnedTickEvent> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let mut walk = Work {
                ctx,
                fresh_empty_trees: false,
            };
            let body_bytes = body.allocation(&mut walk, 1)?;
            let bytes = event_bytes(meta, body_bytes, &mut walk)?;
            let fee = reserve(walk.ctx, bytes, maximum)?;
            Ok(OwnedTickEvent {
                value: Some(WorldEvent {
                    id: meta.id,
                    time: meta.time,
                    caused_by: meta.caused_by.cloned(),
                    body: body.build(),
                }),
                fee,
            })
        })
    }

    pub fn construct_tick_domain_event(
        &mut self,
        meta: TickEventMeta<'_>,
        parts: DomainEventParts<'_>,
        maximum: usize,
    ) -> Result<OwnedTickEvent> {
        self.construct_tick_event_parts(meta, WorldEventBodyParts::Domain(parts), maximum)
    }

    pub fn construct_tick_rule_record(
        &mut self,
        meta: TickEventMeta<'_>,
        parts: RuleDecisionRecordParts<'_>,
        maximum: usize,
    ) -> Result<OwnedTickEvent> {
        self.construct_tick_event_parts(
            meta,
            WorldEventBodyParts::RuleDecisionRecorded(parts),
            maximum,
        )
    }

    pub fn construct_tick_action_override(
        &mut self,
        meta: TickEventMeta<'_>,
        parts: ActionOverrideRecordParts<'_>,
        maximum: usize,
    ) -> Result<OwnedTickEvent> {
        self.construct_tick_event_parts(meta, WorldEventBodyParts::ActionOverridden(parts), maximum)
    }

    pub fn construct_tick_effect_intent(
        &mut self,
        parts: EffectIntentParts<'_>,
        maximum: usize,
    ) -> Result<OwnedTickEffectIntent> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let children = parts.allocation(
                &mut Work {
                    ctx,
                    fresh_empty_trees: false,
                },
                0,
            )?;
            let fee = reserve(ctx, add(size_of::<EffectIntent>(), children)?, maximum)?;
            Ok(OwnedTickEffectIntent(fee.retain(parts.build())))
        })
    }
}

fn measure_event<const RETAINED: bool>(
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    source: &WorldEvent,
) -> Result<usize> {
    ctx.qualify_owned_control_allocations()?;
    let bytes = children::<RETAINED, _, _>(
        source,
        &mut Work {
            ctx,
            fresh_empty_trees: false,
        },
        0,
    )?;
    add(size_of::<WorldEvent>(), bytes)
}

pub(super) fn event_bytes<C: FnMut() -> bool>(
    meta: TickEventMeta<'_>,
    body_bytes: usize,
    walk: &mut Work<'_, '_, C>,
) -> Result<usize> {
    walk.visit(0)?;
    walk.visit(1)?;
    let cause = match meta.caused_by {
        Some(cause) => children::<false, _, _>(cause, walk, 2)?,
        None => 0,
    };
    add(size_of::<WorldEvent>(), add(body_bytes, cause)?)
}
