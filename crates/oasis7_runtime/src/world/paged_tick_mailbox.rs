//! Sparse native mailbox DATA and its P-before/P-after transport.
//!
//! Native WorldState::route_domain_event appends FIFO without a mailbox limit,
//! TTL, or trim. Re-registration replaces the whole cell. No historical graph
//! is cloned here and no append is publication, actor authority, or GEN.
use super::{ControlPageContext, PagedActionError};
use crate::DomainEvent;
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_world_state::control_page_cbor::OwnedTickDomainEvent;
use std::{collections::VecDeque, mem::size_of};

type Result<T> = std::result::Result<T, PagedActionError>;
fn invalid() -> PagedActionError {
    PagedActionError::Invalid("tick mailbox arithmetic")
}
fn add(a: usize, b: usize) -> Result<usize> {
    a.checked_add(b).ok_or_else(invalid)
}
fn mul(a: usize, b: usize) -> Result<usize> {
    a.checked_mul(b).ok_or_else(invalid)
}
fn amount(a: usize) -> Result<u64> {
    u64::try_from(a).map_err(|_| invalid())
}
fn reserve(
    bytes: usize,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<MemoryReservation> {
    if bytes > maximum {
        return Err(PagedActionError::Invalid("tick mailbox maximum bytes"));
    }
    Ok(ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?)
}
fn capacity(required: usize) -> Result<usize> {
    required.checked_next_power_of_two().ok_or_else(invalid)
}

/// Every dynamic allocation has one distinct backing charge. Values precede
/// graph fees, and both buffers precede their backing charges on drop.
pub(super) struct MailboxDelta {
    values: VecDeque<DomainEvent>,
    graph_fees: Vec<MemoryReservation>,
    event_backing: MemoryReservation,
    ledger_backing: MemoryReservation,
    _holder: MemoryReservation,
}
impl MailboxDelta {
    pub(super) fn new<C: FnMut() -> bool>(
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(1, size_of::<Self>() as u64)?;
        let holder = reserve(size_of::<Self>(), maximum, ctx)?;
        let event_backing = reserve(0, maximum, ctx)?;
        let ledger_backing = reserve(0, maximum, ctx)?;
        Ok(Self {
            values: VecDeque::new(),
            graph_fees: Vec::new(),
            event_backing,
            ledger_backing,
            _holder: holder,
        })
    }
    pub(super) fn pay_drop<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        self.check(ctx)?;
        ctx.charge_work(amount(add(self.values.len(), 1)?)?, 0)?;
        for value in &self.values {
            ctx.visit_tick_domain_event_drop_source(value, 0)?;
        }
        Ok(())
    }
    pub(super) fn len(&self) -> usize {
        self.values.len()
    }
    fn check<C: FnMut() -> bool>(&self, ctx: &mut ControlPageContext<'_, C>) -> Result<()> {
        ctx.qualify_owned_control_allocations()?;
        if !self.event_backing.uses_budget(ctx.memory_budget())
            || !self.ledger_backing.uses_budget(ctx.memory_budget())
            || !self._holder.uses_budget(ctx.memory_budget())
        {
            return Err(PagedActionError::Invalid("tick mailbox delta pool"));
        }
        Ok(())
    }
    fn event_capacity<C: FnMut() -> bool>(
        &mut self,
        required: usize,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        if required <= self.values.capacity() {
            return Ok(());
        }
        let capacity = capacity(required)?;
        let bytes = mul(capacity, size_of::<DomainEvent>())?;
        ctx.charge_work(
            amount(add(self.values.len(), 1)?)?,
            amount(add(
                bytes,
                mul(self.values.len(), size_of::<DomainEvent>())?,
            )?)?,
        )?;
        let fee = reserve(bytes, maximum, ctx)?;
        let mut replacement = VecDeque::with_capacity(capacity);
        if replacement.capacity() != capacity {
            return Err(PagedActionError::Invalid("tick mailbox event capacity"));
        }
        replacement.append(&mut self.values);
        drop(std::mem::replace(&mut self.values, replacement));
        // Only the old queue buffer has died. Its event graph fees are intact.
        drop(std::mem::replace(&mut self.event_backing, fee));
        Ok(())
    }
    fn ledger_capacity<C: FnMut() -> bool>(
        &mut self,
        required: usize,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        if required <= self.graph_fees.capacity() {
            return Ok(());
        }
        let capacity = capacity(required)?;
        let bytes = mul(capacity, size_of::<MemoryReservation>())?;
        ctx.charge_work(
            amount(add(self.graph_fees.len(), 1)?)?,
            amount(add(
                bytes,
                mul(self.graph_fees.len(), size_of::<MemoryReservation>())?,
            )?)?,
        )?;
        let fee = reserve(bytes, maximum, ctx)?;
        let mut replacement = Vec::with_capacity(capacity);
        if replacement.capacity() != capacity {
            return Err(PagedActionError::Invalid("tick mailbox ledger capacity"));
        }
        replacement.append(&mut self.graph_fees);
        drop(std::mem::replace(&mut self.graph_fees, replacement));
        drop(std::mem::replace(&mut self.ledger_backing, fee));
        Ok(())
    }
    /// Called only during the real pre-P candidate. The source graph is copied
    /// by the existing same-Model visitor; the sole WS move then consumes its
    /// opaque owner into these two already-funded physical buffers.
    pub(super) fn append<C: FnMut() -> bool>(
        &mut self,
        source: &DomainEvent,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        ctx.contribute(|ctx| {
            self.check(ctx)?;
            let owned: OwnedTickDomainEvent = ctx.clone_tick_domain_event_graph(source, maximum)?;
            let required = add(self.values.len(), 1)?;
            self.event_capacity(required, maximum, ctx)?;
            self.ledger_capacity(required, maximum, ctx)?;
            owned.append_into_preallocated(
                &mut self.values,
                &mut self.graph_fees,
                &self.event_backing,
                &self.ledger_backing,
                ctx,
            )?;
            Ok(())
        })
    }
}

/// Complete logical mailbox over an unchanged base or a fresh registration,
/// followed by its accepted DATA delta. Raw AgentCell does not stand for this
/// view. Each actual read/terminal probe is charged before returning a borrow.
type MailboxProjectionParts<'a> = (
    &'a VecDeque<DomainEvent>,
    (&'a [DomainEvent], &'a [DomainEvent]),
);

pub(in crate::world) struct MailboxRead<'a> {
    base: &'a VecDeque<DomainEvent>,
    delta: Option<&'a MailboxDelta>,
}
impl<'a> MailboxRead<'a> {
    pub(super) fn new(base: &'a VecDeque<DomainEvent>, delta: Option<&'a MailboxDelta>) -> Self {
        Self { base, delta }
    }
    pub(in crate::world) fn len<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<usize> {
        ctx.charge_work(1, 0)?;
        add(self.base.len(), self.delta.map_or(0, MailboxDelta::len))
    }
    pub(in crate::world) fn get<C: FnMut() -> bool>(
        &self,
        ordinal: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&'a DomainEvent>> {
        ctx.charge_work(1, 0)?;
        if ordinal < self.base.len() {
            return Ok(self.base.get(ordinal));
        }
        Ok(self
            .delta
            .and_then(|delta| delta.values.get(ordinal - self.base.len())))
    }
    pub(super) fn projection_parts<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<MailboxProjectionParts<'a>> {
        ctx.charge_work(1, 0)?;
        if let Some(delta) = self.delta {
            delta.check(ctx)?;
        }
        Ok((
            self.base,
            self.delta
                .map_or((&[][..], &[][..]), |delta| delta.values.as_slices()),
        ))
    }
    pub(super) fn cursor(&self) -> MailboxCursor<'a> {
        MailboxCursor {
            view: Self {
                base: self.base,
                delta: self.delta,
            },
            next: 0,
        }
    }
}
pub(super) struct MailboxCursor<'a> {
    view: MailboxRead<'a>,
    next: usize,
}
impl<'a> MailboxCursor<'a> {
    pub(super) fn next<C: FnMut() -> bool>(
        &mut self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&'a DomainEvent>> {
        let value = self.view.get(self.next, ctx)?;
        if value.is_some() {
            self.next = add(self.next, 1)?;
        }
        Ok(value)
    }
}
