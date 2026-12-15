//! Sparse native mailbox DATA and its P-before/P-after transport.
//!
//! Native WorldState::route_domain_event appends FIFO without a mailbox limit,
//! TTL, or trim. Re-registration replaces the whole cell. No historical graph
//! is cloned here and no append is publication, actor authority, or GEN.
use super::{ControlPageContext, PagedActionError};
use crate::DomainEvent;
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_world_state::control_page_cbor::PreparedTickMailboxEvent;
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
        &self,
        required: usize,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<(VecDeque<DomainEvent>, MemoryReservation)>> {
        if required <= self.values.capacity() {
            return Ok(None);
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
        let replacement = VecDeque::with_capacity(capacity);
        if replacement.capacity() != capacity {
            return Err(PagedActionError::Invalid("tick mailbox event capacity"));
        }
        Ok(Some((replacement, fee)))
    }

    fn ledger_capacity<C: FnMut() -> bool>(
        &self,
        required: usize,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<(Vec<MemoryReservation>, MemoryReservation)>> {
        if required <= self.graph_fees.capacity() {
            return Ok(None);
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
        let replacement = Vec::with_capacity(capacity);
        if replacement.capacity() != capacity {
            return Err(PagedActionError::Invalid("tick mailbox ledger capacity"));
        }
        Ok(Some((replacement, fee)))
    }

    pub(super) fn prepare_append<C: FnMut() -> bool>(
        &self,
        source: &DomainEvent,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedMailboxAppend> {
        ctx.contribute(|ctx| {
            self.check(ctx)?;
            let owned = ctx.clone_tick_domain_event_graph(source, maximum)?;
            let required = add(self.values.len(), 1)?;
            let events = self.event_capacity(required, maximum, ctx)?;
            let ledger = self.ledger_capacity(required, maximum, ctx)?;
            Ok(PreparedMailboxAppend {
                events,
                ledger,
                event: owned.prepare_mailbox_install(ctx)?,
            })
        })
    }
}

pub(super) struct PreparedMailboxAppend {
    events: Option<(VecDeque<DomainEvent>, MemoryReservation)>,
    ledger: Option<(Vec<MemoryReservation>, MemoryReservation)>,
    event: PreparedTickMailboxEvent,
}

impl PreparedMailboxAppend {
    pub(super) fn apply(self, target: &mut MailboxDelta) {
        if let Some((mut replacement, fee)) = self.events {
            replacement.append(&mut target.values);
            drop(std::mem::replace(&mut target.values, replacement));
            drop(std::mem::replace(&mut target.event_backing, fee));
        }
        if let Some((mut replacement, fee)) = self.ledger {
            replacement.append(&mut target.graph_fees);
            drop(std::mem::replace(&mut target.graph_fees, replacement));
            drop(std::mem::replace(&mut target.ledger_backing, fee));
        }
        self.event.install(
            &mut target.values,
            &mut target.graph_fees,
            &target.event_backing,
            &target.ledger_backing,
        );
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
impl MailboxDelta {
    pub(super) fn prepare_handoff(
        mut self,
        prefix: usize,
        prior: usize,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<(VecDeque<DomainEvent>, MemoryReservation, MemoryReservation)> {
        self.check(ctx)?;
        let count = add(prefix, self.values.len())?;
        ctx.charge_work(
            amount(count)?,
            amount(mul(count, size_of::<DomainEvent>())?)?,
        )?;
        if let Some((mut buffer, fee)) = self.event_capacity(count, maximum, ctx)? {
            buffer.append(&mut self.values);
            self.values = buffer;
            self.event_backing = fee;
        }
        let mut children = reserve(prior, maximum, ctx)?;
        for mut fee in self.graph_fees {
            children.merge(&mut fee).map_err(|_| invalid())?;
        }
        Ok((self.values, self.event_backing, children))
    }
}
