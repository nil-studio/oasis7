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

#[path = "paged_tick_mailbox_install.rs"]
mod install;
pub(super) use install::PreparedMailboxes;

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

/// Per-canonical-cell funding. None is only pre-existing Hot/native backing;
/// it never asserts that a newly allocated buffer is free. Graph ownership is
/// kept separate so replacing a buffer cannot retire still-live event graphs.
#[derive(Default)]
pub(super) struct MailboxFunding {
    event_backing: Option<MemoryReservation>,
    graph_fees: Vec<MemoryReservation>,
    ledger_backing: Option<MemoryReservation>,
}
/// Only fee metadata and key skeletons are rebuilt before P. Unchanged Agent
/// cells and old DomainEvent graphs are never traversed or copied for this.
#[derive(Default)]
pub(in crate::world) struct MailboxAllocations {
    entries: Vec<(String, MailboxFunding)>,
    _structure: Option<MemoryReservation>,
}

/// A concrete pending row has no source borrow after preparation. The outer
/// actor installer must keep its key/source mapping under the real Ready
/// binding, and must drop a replaced old cell before clearing its old funding.
pub(super) struct PreparedMailboxRow {
    delta: MailboxDelta,
    replacement: Option<VecDeque<DomainEvent>>,
    replacement_fee: Option<MemoryReservation>,
    source_len: usize,
    source_capacity: usize,
    previous_fee_count: usize,
}
impl PreparedMailboxRow {
    /// P-before: `base` is the real latest cell mailbox (fresh and empty after
    /// registration); `previous` is only the funding for that actual source.
    /// A registration reset must supply empty funding here and retire the old
    /// canonical funding only after its old cell has actually died at install.
    pub(super) fn prepare<C: FnMut() -> bool>(
        mut delta: MailboxDelta,
        base: &VecDeque<DomainEvent>,
        previous: &MailboxFunding,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self> {
        delta.check(ctx)?;
        ctx.charge_work(amount(add(previous.graph_fees.len(), 1)?)?, 0)?;
        for fee in &previous.graph_fees {
            if !fee.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid(
                    "tick mailbox previous graph pool",
                ));
            }
        }
        ctx.charge_work(3, 0)?;
        for fee in [&previous.event_backing, &previous.ledger_backing]
            .into_iter()
            .flatten()
        {
            if !fee.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid(
                    "tick mailbox previous backing pool",
                ));
            }
        }
        ctx.charge_work(2, 0)?;
        let source_len = base.len();
        let source_capacity = base.capacity();
        let source_bytes = mul(source_capacity, size_of::<DomainEvent>())?;
        let old_ledger_bytes = mul(
            previous.graph_fees.capacity(),
            size_of::<MemoryReservation>(),
        )?;
        if previous
            .event_backing
            .as_ref()
            .is_some_and(|fee| fee.bytes() < source_bytes)
            || previous
                .ledger_backing
                .as_ref()
                .is_some_and(|fee| fee.bytes() < old_ledger_bytes)
        {
            return Err(PagedActionError::Invalid(
                "tick mailbox previous backing bytes",
            ));
        }
        let required = add(source_len, delta.values.len())?;
        let fees = add(previous.graph_fees.len(), delta.graph_fees.len())?;
        delta.ledger_capacity(fees, maximum, ctx)?;
        // Actual future ledger appends and both terminal metadata operations.
        ctx.charge_work(
            amount(add(previous.graph_fees.len(), 2)?)?,
            amount(mul(
                previous.graph_fees.len(),
                size_of::<MemoryReservation>(),
            )?)?,
        )?;
        let replace = source_capacity < required;
        let moved = if replace {
            required
        } else {
            delta.values.len()
        };
        ctx.charge_work(
            amount(add(moved, 2)?)?,
            amount(mul(moved, size_of::<DomainEvent>())?)?,
        )?;
        // Declare the new backing fee before its empty queue, so partial-error
        // destruction never returns its reservation while the buffer is live.
        let replacement_fee = if replace {
            Some(reserve(
                mul(required, size_of::<DomainEvent>())?,
                maximum,
                ctx,
            )?)
        } else {
            None
        };
        let replacement = if replace {
            let queue = VecDeque::with_capacity(required);
            if queue.capacity() != required {
                return Err(PagedActionError::Invalid("tick final mailbox capacity"));
            }
            Some(queue)
        } else {
            None
        };
        Ok(Self {
            delta,
            replacement,
            replacement_fee,
            source_len,
            source_capacity,
            previous_fee_count: previous.graph_fees.len(),
        })
    }
    /// P-after: pure pre-admitted moves. No budget/context operation, merge,
    /// split, fallible WS bridge, cloning, or buffer allocation occurs here.
    pub(super) fn install(
        self,
        target: &mut VecDeque<DomainEvent>,
        previous: &mut MailboxFunding,
    ) -> MailboxFunding {
        let Self {
            replacement_fee,
            mut replacement,
            mut delta,
            source_len,
            source_capacity,
            previous_fee_count,
        } = self;
        assert_eq!(target.len(), source_len, "prepared mailbox source length");
        assert_eq!(
            target.capacity(),
            source_capacity,
            "prepared mailbox source backing"
        );
        assert_eq!(
            previous.graph_fees.len(),
            previous_fee_count,
            "prepared mailbox fee source"
        );
        delta.graph_fees.append(&mut previous.graph_fees);
        // Empty old fee-vector storage dies before its corresponding backing.
        drop(std::mem::take(&mut previous.graph_fees));
        drop(previous.ledger_backing.take());
        let event_backing = if let Some(mut queue) = replacement.take() {
            queue.append(target);
            queue.append(&mut delta.values);
            drop(std::mem::replace(target, queue));
            drop(previous.event_backing.take());
            replacement_fee
        } else {
            target.append(&mut delta.values);
            previous.event_backing.take()
        };
        // The now-empty pending queue buffer dies before its own backing fee.
        drop(std::mem::take(&mut delta.values));
        let MailboxDelta {
            values,
            graph_fees,
            event_backing: pending_fee,
            ledger_backing,
            _holder,
        } = delta;
        drop(values);
        drop(pending_fee);
        drop(_holder);
        MailboxFunding {
            event_backing,
            graph_fees,
            ledger_backing: Some(ledger_backing),
        }
    }
}
