//! Close the native Claim epoch over a funded, immutable roster of raw targets.

use super::super::{TickFrame, claim_due::ClaimGrantStages};
use super::{
    ClaimRosterStage, ClaimRows, ControlPageContext, MemoryClass, MemoryReservation,
    PagedActionError, Result,
};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use std::{cmp::Ordering, mem::size_of};

const CAPACITY: &str = "tick claim roster exceeds paid capacity";
const REFUSED: &str = "tick claim epoch publication refused";

struct ClaimEpochRoster {
    previous: u64,
    targets: Vec<Box<str>>,
    _memory: MemoryReservation,
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Consume the private Tick frame through the actual native due-claim
    /// successors. The caller must propagate refusal instead of sealing its
    /// surrounding transaction. No partially advanced frame escapes failure.
    // dark: #8600
    pub(in super::super) fn contribute_claim_epochs(
        mut self,
        grants: ClaimGrantStages<'_>,
        maximum: usize,
        mut admit: impl FnMut(ClaimRosterStage<'_>, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<Self> {
        let current = self.claim_due_epoch();
        let Some(roster) =
            self.contribute(|ctx| self.claims.prepare_epoch_roster(current, maximum, ctx))?
        else {
            return Ok(self);
        };
        for target in &roster.targets {
            self.contribute_claim_due(target, grants, maximum, |events, ctx| {
                if admit(ClaimRosterStage::Due(events), ctx)? {
                    Ok(true)
                } else {
                    Err(PagedActionError::Invalid(REFUSED))
                }
            })?;
        }
        // The raw IDs no longer need storage once their successors were read.
        let previous = roster.previous;
        drop(roster);
        self.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, size_of::<u64>() as u64)?;
            if admit(ClaimRosterStage::Epoch { previous, current }, ctx)? {
                Ok(())
            } else {
                Err(PagedActionError::Invalid(REFUSED))
            }
        })?;
        self.claims.last_epoch = Some(current);
        Ok(self)
    }
}

impl ClaimRows<'_> {
    fn prepare_epoch_roster<C: FnMut() -> bool>(
        &self,
        current: u64,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<ClaimEpochRoster>> {
        let previous = self.last_epoch(ctx)?;
        if current <= previous {
            return Ok(None);
        }
        let mut count = 0_usize;
        let mut bytes = 0_usize;
        self.visit_roster(ctx, |target, ctx| {
            ctx.charge_work(1, target.len() as u64)?;
            count = count
                .checked_add(1)
                .ok_or(PagedActionError::Invalid(CAPACITY))?;
            bytes = bytes
                .checked_add(size_of::<Box<str>>())
                .and_then(|bytes| bytes.checked_add(target.len()))
                .filter(|&bytes| bytes <= maximum)
                .ok_or(PagedActionError::Invalid(CAPACITY))?;
            Ok(())
        })?;
        let memory = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let mut targets = Vec::with_capacity(count);
        self.visit_roster(ctx, |target, ctx| {
            ctx.charge_work(1, target.len() as u64)?;
            targets.push(Box::from(target));
            Ok(())
        })?;
        Ok(Some(ClaimEpochRoster {
            previous,
            targets,
            _memory: memory,
        }))
    }

    /// Effective raw outer-row order. `target_agent_id` is deliberately not
    /// deduplicated or sorted independently of its native outer row.
    fn visit_roster<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
        mut visit: impl FnMut(&str, &mut ControlPageContext<'_, C>) -> Result<()>,
    ) -> Result<()> {
        let mut retained = self.base.agent_claims.iter().peekable();
        let mut staged = self.rows.iter().peekable();
        loop {
            let order = match (retained.peek(), staged.peek()) {
                (Some((left, _)), Some((right, _))) => {
                    ctx.charge_work(1, left.len().saturating_add(right.len()) as u64)?;
                    left.cmp(right)
                }
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => break,
            };
            ctx.charge_work(1, 0)?;
            if order == Ordering::Less {
                let (outer, row) = retained.next().expect("retained row peeked");
                if self.tombstones.accepted(outer, ctx)?.is_none() {
                    visit(&row.target_agent_id, ctx)?;
                }
            } else {
                if order == Ordering::Equal {
                    let _ = retained.next();
                }
                let (_, row) = staged.next().expect("staged row peeked");
                ctx.charge_work(1, 0)?;
                if !row.fee.uses_budget(ctx.memory_budget())
                    || !row._key_fee.uses_budget(ctx.memory_budget())
                {
                    return Err(PagedActionError::Invalid(CAPACITY));
                }
                visit(&row.value.target_agent_id, ctx)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "paged_tick_claim_roster_tests.rs"]
pub(in super::super) mod tests;
use oasis7_world_state::control_page_cbor::{OwnedTickDomainEvent, OwnedTickEvent};
pub(in crate::world) struct EpochEvent(OwnedTickEvent);
impl EpochEvent {
    pub(in crate::world) fn into_owned(self) -> OwnedTickEvent {
        self.0
    }
}
impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(in super::super) fn append_epoch_body(
        &mut self,
        body: OwnedTickDomainEvent,
        maximum: usize,
    ) -> Result<()> {
        let meta = self
            .commands
            .stage
            .as_ref()
            .ok_or(PagedActionError::Invalid(CAPACITY))?
            .module_event_metadata();
        let event = self.contribute(|ctx| Ok(ctx.wrap_tick_domain_event(meta, body, maximum)?))?;
        let control = self.control;
        let agents = &mut self.agents;
        self.commands
            .stage
            .as_mut()
            .ok_or(PagedActionError::Invalid(CAPACITY))?
            .append_system_tail(
                control,
                super::super::SystemTailEvent::Epoch(EpochEvent(event)),
                |body| {
                    control.with_io(|tx, _, _, ctx| {
                        tx.contribute(|_| agents.route_mailbox_data(body, maximum, ctx))
                    })
                },
            )?;
        Ok(())
    }
    pub(in super::super) fn publish_claim_epochs(&mut self, maximum: usize) -> Result<()> {
        let current = self.claim_due_epoch();
        let Some(roster) =
            self.contribute(|ctx| self.claims.prepare_epoch_roster(current, maximum, ctx))?
        else {
            return Ok(());
        };
        for target in &roster.targets {
            if let Some(events) =
                self.contribute_claim_due(target, &[], maximum, |_, _| Ok(true))?
            {
                self.append_epoch_body(events.first, maximum)?;
                if let Some(body) = events.followup {
                    self.append_epoch_body(body, maximum)?;
                }
            }
        }
        self.claims.last_epoch = Some(current);
        Ok(())
    }
}
