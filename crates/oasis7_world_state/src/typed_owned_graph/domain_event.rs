//! Controlled construction and wrapping of an owned DomainEvent graph.
//!
//! This does not grant event publication authority. The caller supplies the
//! allocator metadata and later transfers the resulting owner to the real
//! indexed Stage port.
use super::*;
use crate::{
    events::DomainEvent,
    world_event::{WorldEvent, WorldEventBody},
};

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Construct one opaque domain graph using the existing generated Parts
    /// schema. This is DATA only; wrapping it later rechecks the final nesting
    /// depth and does not trust how this owner was produced.
    pub fn construct_tick_domain_event_body(
        &mut self,
        parts: DomainEventParts<'_>,
        maximum: usize,
    ) -> Result<OwnedTickDomainEvent> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let mut work = Work {
                ctx,
                fresh_empty_trees: false,
            };
            let body_bytes = parts.allocation(&mut work, 0)?;
            let bytes = add(size_of::<DomainEvent>(), body_bytes)?;
            let fee = reserve(work.ctx, bytes, maximum)?;
            Ok(OwnedTickDomainEvent {
                value: Some(parts.build()),
                fee,
            })
        })
    }

    /// Move an opaque paid DomainEvent into a fully owned WorldEvent without
    /// cloning its body. The body scan requalifies depth at the actual
    /// WorldEvent nesting regardless of which closed owner constructor made
    /// it; the returned layout bound is deliberately ignored because each
    /// existing owner constructor funds its own actual fresh graph.
    pub fn wrap_tick_domain_event(
        &mut self,
        meta: TickEventMeta<'_>,
        body: OwnedTickDomainEvent,
        maximum: usize,
    ) -> Result<OwnedTickEvent> {
        self.run(|ctx| wrap_tick_domain_event_inner(meta, body, maximum, ctx))
    }
}

fn wrap_tick_domain_event_inner<C: FnMut() -> bool>(
    meta: TickEventMeta<'_>,
    mut body: OwnedTickDomainEvent,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickEvent> {
    ctx.qualify_owned_control_allocations()?;
    if !body.fee.uses_budget(ctx.memory_budget()) {
        return Err(ControlPageError::Invalid(
            "tick domain event wrapper reservation pool",
        ));
    }

    let value = body
        .value
        .as_ref()
        .expect("owned tick domain event must retain its value");
    let mut work = Work {
        ctx,
        fresh_empty_trees: false,
    };
    // This walk is required because an OwnedTickDomainEvent can also come from
    // the domain-root clone constructor. Its earlier depth check did not
    // include the WorldEvent/WorldEventBody ancestors. The retained-size
    // estimate can overstate fresh empty trees, so it is used only for its
    // charged graph walk and depth checks, never as a second fee authority.
    let _ = children::<true, _, _>(value, &mut work, 2)?;
    let event_bytes = event_bytes(meta, 0, &mut work)?;
    let header_bytes = event_bytes
        .checked_sub(size_of::<DomainEvent>())
        .ok_or_else(overflow)?;
    let total_bytes = add(body.fee.bytes(), header_bytes)?;
    if total_bytes > maximum {
        return Err(ValueTreeError::ResourceLimited("typed owned graph allocation").into());
    }
    let mut header_fee = reserve(work.ctx, header_bytes, maximum)?;

    // Pool identity was checked before scanning and both charges are still
    // held. Merge must succeed before either owner is destructured or moved.
    body.fee
        .merge(&mut header_fee)
        .map_err(ControlPageError::Invalid)?;
    if body.fee.bytes() > maximum {
        return Err(ValueTreeError::ResourceLimited("typed owned graph allocation").into());
    }

    // Clone metadata while the opaque body owner still holds its value before
    // its reservation; only after this last allocation can the body be moved.
    let cause = meta.caused_by.cloned();
    let OwnedTickDomainEvent { mut value, fee } = body;
    let event = WorldEvent {
        id: meta.id,
        time: meta.time,
        caused_by: cause,
        body: WorldEventBody::Domain(value.take().expect("owned tick domain event")),
    };
    Ok(OwnedTickEvent {
        value: Some(event),
        fee,
    })
}

#[cfg(test)]
#[path = "domain_event_tests.rs"]
mod tests;
