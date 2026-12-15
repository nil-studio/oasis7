//! Attribute actual private results to admitted originals in order. No
//! second queue, caller-supplied balance, event body or client receipt.
use super::super::super::PublishedActionResult;
use super::*;
use crate::world::stage_s1_paid_gameplay::{
    construction_spend, expired_receipt, factory_action, make_receipt,
};
use crate::{Action, CausedBy};
use oasis7_client_api::orthogonal_response::IntentReceipt;
use oasis7_world_state::session_delegation::SessionQuotaSpend;
use std::sync::Arc;

fn invalid() -> PagedActionError {
    PagedActionError::Invalid("Stage S1 business operation binding")
}

pub(in super::super::super) struct BusinessLedger {
    tick: u64,
    count: usize,
    prefix: usize,
    spends: Vec<SessionQuotaSpend>,
    operations: Vec<StageS1OriginalOperation>,
    // Release backing after the vectors even when the admission loan drops first.
    fee: Arc<MemoryReservation>,
}

impl BusinessLedger {
    pub(in super::super::super) fn originals(&self) -> &[StageS1OriginalOperation] {
        &self.operations
    }
    pub(super) fn bytes(count: usize) -> usize {
        size_of::<Self>()
            + size_of::<MemoryReservation>()
            + 2 * size_of::<usize>()
            + count
                * (size_of::<SessionQuotaSpend>()
                    + size_of::<StageS1OriginalOperation>()
                    + MAX_INTENT_BYTES)
    }
    pub(super) fn new<C: FnMut() -> bool>(
        tick: u64,
        count: usize,
        fee: Arc<MemoryReservation>,
        authority: Option<&PreparedSessionPrefix<'_>>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, PagedActionError> {
        let prefix = authority.map_or(0, |p| p.operations.len());
        let mut spends = Vec::new();
        let mut operations = Vec::new();
        spends.try_reserve_exact(count).map_err(|_| invalid())?;
        operations.try_reserve_exact(count).map_err(|_| invalid())?;
        if spends.capacity() != count || operations.capacity() != count {
            return Err(invalid());
        }
        if let Some(p) = authority {
            p.append_wal_operations(&mut operations, ctx)?;
        }
        Ok(Self {
            prefix,
            tick,
            count,
            fee,
            spends,
            operations,
        })
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(in super::super) fn require_complete_business(&self) -> Result<(), PagedActionError> {
        if self
            .stage_s1_batch
            .as_ref()
            .is_some_and(|ledger| ledger.operations.len() != ledger.count)
        {
            return Err(invalid());
        }
        Ok(())
    }

    pub(in super::super) fn business_spends(
        &self,
        tick: u64,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<&[SessionQuotaSpend], PagedActionError> {
        let Some(ledger) = &self.stage_s1_batch else {
            return Ok(&[]);
        };
        ctx.charge_work(2, 0)?;
        if tick != ledger.tick || !ledger.fee.uses_budget(ctx.memory_budget()) {
            return Err(invalid());
        }
        Ok(&ledger.spends)
    }

    // dark: #8600
    pub(in super::super::super) fn stage_s1_business_operations(
        &self,
        batch: &Admitted<'_>,
    ) -> Result<&[StageS1OriginalOperation], PagedActionError> {
        self.contribute(|ctx| {
            let ledger = self.stage_s1_batch.as_ref().ok_or_else(invalid)?;
            self.business_spends(ledger.tick, ctx)?;
            if !Arc::ptr_eq(&batch.fee, &ledger.fee) || ledger.operations.len() != ledger.count {
                return Err(invalid());
            }
            Ok(&ledger.operations[ledger.prefix..])
        })
    }

    /// The original-record writer consumes one contiguous authority and
    /// business ledger. A partial batch cannot lend even its first receipt.
    pub(in super::super::super) fn stage_s1_batch_operations(
        &self,
        batch: &Admitted<'_>,
    ) -> Result<&[StageS1OriginalOperation], PagedActionError> {
        self.stage_s1_business_operations(batch)?;
        Ok(&self
            .stage_s1_batch
            .as_ref()
            .expect("qualified business ledger")
            .operations)
    }

    /// Call at the command boundary after routing all private action events.
    /// Expired originals never take a front. A rejected or substituted build
    /// cannot fabricate a debit or advance the caller to the autonomous tail.
    // dark: #8600
    pub(in super::super::super) fn record_stage_s1_build(
        &mut self,
        batch: &Admitted<'_>,
        published: Option<(u64, &PublishedActionResult)>,
        maximum: usize,
    ) -> Result<(), PagedActionError> {
        let (row, tick, start, end) = self.contribute(|ctx| {
            let ledger = self.stage_s1_batch.as_ref().ok_or_else(invalid)?;
            self.business_spends(ledger.tick, ctx)?;
            if !Arc::ptr_eq(&batch.fee, &ledger.fee)
                || !batch.ordered.uses_budget(ctx.memory_budget())
            {
                return Err(invalid());
            }
            let row = batch
                .ordered
                .get(
                    ledger
                        .operations
                        .len()
                        .checked_sub(ledger.prefix)
                        .ok_or_else(invalid)?,
                )
                .ok_or_else(invalid)?;
            if row.ordinal as usize != ledger.operations.len() {
                return Err(invalid());
            }
            let start = ledger.operations.last().map_or(0, |op| op.event_end);
            let count = self
                .commands
                .stage
                .as_ref()
                .ok_or_else(invalid)?
                .private_event_count();
            let expired = row.intent.max_tick_expiry < ledger.tick;
            if expired != published.is_none() || start > count {
                return Err(invalid());
            }
            ctx.charge_work(
                5,
                (row.intent.signed_bytes.len() * 4 + size_of::<StageS1OriginalOperation>()) as u64,
            )?;
            Ok((row, ledger.tick, start, if expired { start } else { count }))
        })?;
        let (receipt, spend) = if let Some((action_id, result)) = published {
            let stage = self.commands.stage.as_ref().expect("checked journal");
            if !(start..end).contains(&result.index) {
                return self.contribute(|_| Err(invalid()));
            }
            for index in start..end {
                if index == result.index {
                    continue;
                }
                stage.with_private_tick_event(self.control, index, |event, _| {
                    if matches!(
                        event.body,
                        WorldEventBody::Domain(crate::DomainEvent::FactoryBuildStarted { .. })
                    ) {
                        return Err(invalid());
                    }
                    Ok(())
                })?;
            }
            stage.with_private_tick_event(self.control, result.index, |event, ctx| {
                if event.id != result.id || event.caused_by != Some(CausedBy::Action(action_id)) {
                    return Err(invalid());
                }
                paid_build(row, tick, action_id, event, maximum, ctx)
            })?
        } else {
            (expired_receipt(&row.envelope, &row.intent, tick), 0)
        };
        let (op, charge) = self.contribute(|ctx| {
            let intent = &row.intent;
            let prior = self.business_spends(tick, ctx)?;
            ctx.charge_work(prior.len() as u64, size_of_val(prior) as u64)?;
            let before = match prior
                .iter()
                .rev()
                .find(|s| s.actor == intent.actor_pubkey && s.epoch == intent.session_epoch)
            {
                Some(s) => s.before.checked_add(s.amount).ok_or_else(invalid)?,
                None => row.starting_spend,
            };
            if before.checked_add(spend).ok_or_else(invalid)? > intent.delegation.max_quota_spend {
                return Err(denied(ctx, "Stage S1 cumulative quota")?);
            }
            let charge = (spend != 0).then_some(SessionQuotaSpend {
                actor: intent.actor_pubkey,
                epoch: intent.session_epoch,
                before,
                amount: spend,
            });
            let mut original = Vec::new();
            original
                .try_reserve_exact(intent.signed_bytes.len())
                .map_err(|_| invalid())?;
            if original.capacity() != intent.signed_bytes.len() {
                return Err(invalid());
            }
            original.extend_from_slice(intent.signed_bytes);
            Ok((
                StageS1OriginalOperation {
                    kind: StageS1OriginalKind::Intent,
                    original,
                    actor: intent.actor_pubkey,
                    epoch: intent.session_epoch,
                    sequence: intent.client_seq,
                    digest: receipt.original_intent_digest,
                    receipt: StageS1OriginalReceipt::Intent(receipt),
                    ordinal: row.ordinal,
                    event_start: start,
                    event_end: end,
                    spend,
                },
                charge,
            ))
        })?;
        let ledger = self.stage_s1_batch.as_mut().expect("checked ledger");
        if let Some(charge) = charge {
            ledger.spends.push(charge);
        }
        ledger.operations.push(op);
        Ok(())
    }
}

fn paid_build<C: FnMut() -> bool>(
    row: &Original<'_>,
    tick: u64,
    action_id: u64,
    event: &WorldEvent,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(IntentReceipt, u64), PagedActionError> {
    let graph = ctx.tick_event_retained_allocation(event)?;
    let bytes = graph
        .checked_add(size_of::<WorldEvent>() + MAX_INTENT_BYTES)
        .and_then(|n| n.checked_mul(16))
        .ok_or_else(invalid)?;
    if bytes > maximum {
        return Err(invalid());
    }
    ctx.charge_work(bytes as u64, bytes as u64)?;
    let _scratch = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    let Action::BuildFactory {
        builder_agent_id,
        site_id,
        spec,
    } = factory_action(&row.envelope).map_err(|_| invalid())?
    else {
        return Err(invalid());
    };
    let spend = construction_spend(event, action_id, &builder_agent_id, &site_id, &spec)
        .map_err(|_| invalid())?;
    let receipt = make_receipt(&row.intent, tick, spend, event).map_err(|_| invalid())?;
    Ok((receipt, spend))
}
