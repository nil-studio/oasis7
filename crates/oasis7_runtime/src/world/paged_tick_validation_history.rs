//! Fund replacements of only the affected job list before publishing an output.
use super::super::{
    build_factory::MapGrowth,
    recipe_rows::{invalid, pay_id_lookup},
};
use super::*;
use crate::{
    ActionId, ProductValidationAttemptV1 as Attempt, ProductValidationReceiptV1 as Receipt, World,
};
use oasis7_world_state::state::TickPaidRow;
use std::collections::BTreeMap;

type Rows<T> = BTreeMap<ActionId, TickPaidRow<Vec<T>>>;

fn latest<'a, T, C: FnMut() -> bool>(
    base: &'a BTreeMap<ActionId, Vec<T>>,
    changes: &'a Rows<T>,
    id: ActionId,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<&'a [T]> {
    pay_id_lookup(changes.len(), ctx)?;
    pay_id_lookup(base.len(), ctx)?;
    let rows = if let Some(row) = changes.get(&id) {
        if !row.0.uses_budget(ctx.memory_budget()) {
            return Err(invalid());
        }
        ctx.charge_work(row.0.len() as u64, row.0.reserved_bytes() as u64)?;
        row.0.as_slice()
    } else {
        base.get(&id).map_or(&[][..], Vec::as_slice)
    };
    ctx.charge_work(rows.len() as u64, std::mem::size_of_val(rows) as u64)?;
    Ok(rows)
}

fn pay_patch<T, C: FnMut() -> bool>(
    base: &BTreeMap<ActionId, Vec<T>>,
    edits: &Rows<T>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    if edits.is_empty() {
        return Ok(());
    }
    let visits = base
        .len()
        .checked_add(edits.len())
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(invalid)?;
    ctx.charge_work(
        visits as u64,
        visits.checked_mul(16).ok_or_else(invalid)? as u64,
    )?;
    for row in edits.values() {
        if !row.0.uses_budget(ctx.memory_budget()) {
            return Err(invalid());
        }
        for _ in 0..4 {
            pay_id_lookup(base.len(), ctx)?;
        }
    }
    Ok(())
}

impl ProductRows<'_> {
    pub(in super::super) fn already_delivered<C: FnMut() -> bool>(
        &self,
        key: (ActionId, u32),
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool> {
        if self.delivered.is_empty() {
            return Ok(false);
        }
        if !self
            .delivery_nodes
            .as_ref()
            .is_some_and(|fee| fee.uses_budget(ctx.memory_budget()))
        {
            return Err(invalid());
        }
        pay_id_lookup(self.delivered.len(), ctx)?;
        pay_id_lookup(self.delivered.len(), ctx)?;
        Ok(self.delivered.contains(&key))
    }
    pub(in super::super) fn pay_history<C: FnMut() -> bool>(
        &self,
        state: &WorldState,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        self.qualify(ctx)?;
        pay_patch(
            &state.product_validation_receipts,
            &self.history.receipts,
            ctx,
        )?;
        pay_patch(
            &state.product_validation_attempts,
            &self.history.attempts,
            ctx,
        )
    }
    pub(in super::super) fn receipts<'a, C: FnMut() -> bool>(
        &'a self,
        state: &'a WorldState,
        id: ActionId,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<&'a [Receipt]> {
        self.qualify(ctx)?;
        latest(
            &state.product_validation_receipts,
            &self.history.receipts,
            id,
            ctx,
        )
    }
    pub(in super::super) fn attempts<'a, C: FnMut() -> bool>(
        &'a self,
        state: &'a WorldState,
        id: ActionId,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<&'a [Attempt]> {
        self.qualify(ctx)?;
        latest(
            &state.product_validation_attempts,
            &self.history.attempts,
            id,
            ctx,
        )
    }
    fn growth<T, C: FnMut() -> bool>(
        &self,
        rows: &Rows<T>,
        slot: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<MapGrowth> {
        let count = rows.len().checked_add(1).ok_or_else(invalid)?;
        pay_id_lookup(count, ctx)?;
        MapGrowth::prepare::<ActionId, TickPaidRow<Vec<T>>, _>(
            count,
            self.nodes[slot].as_ref(),
            ctx,
        )
    }
}

enum Replacement {
    Attempt(TickPaidRow<Vec<Attempt>>),
    Record(TickPaidRow<Vec<Receipt>>),
}

pub(in super::super) struct HistoryWrite {
    id: ActionId,
    growth: MapGrowth,
    replacement: Replacement,
    summary: Option<ReservedValue<LastProductValidationState>>,
    actor: Option<PreparedBuildActor>,
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(in super::super) fn prepare_output_history(
        &self,
        event: &DomainEvent,
        maximum: usize,
    ) -> Result<HistoryWrite> {
        self.contribute(|ctx| self.output_history(event, maximum, ctx))
    }
    fn output_history(
        &self,
        event: &DomainEvent,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<HistoryWrite> {
        let state = &self.base.state;
        let rows = &self.products;
        ctx.charge_tick_profile_validation(event)?;
        pay_id_lookup(state.settled_recipe_job_ids.len(), ctx)?;
        match event {
            DomainEvent::ProductValidationAttemptStarted { attempt } => {
                let id = attempt.job_id;
                if id == 0 || attempt.module_id.trim().is_empty() {
                    return Err(invalid());
                }
                let current = rows.attempts(state, id, ctx)?;
                let existing = current
                    .iter()
                    .find(|r| r.validation_index == attempt.validation_index);
                let settled = state.settled_recipe_job_ids.contains(&id);
                if !settled && existing.is_some_and(|r| r != attempt) {
                    return Err(invalid());
                }
                let add = (!settled && existing.is_none()).then_some(attempt);
                let copy = ctx.extend_tick_validation_attempts(current, add, maximum)?;
                Ok(HistoryWrite {
                    id,
                    replacement: Replacement::Attempt(TickPaidRow(copy)),
                    growth: rows.growth(&rows.history.attempts, 0, ctx)?,
                    summary: None,
                    actor: None,
                })
            }
            DomainEvent::ProductValidationRecorded { receipt } => {
                let id = receipt.job_id;
                let current = rows.receipts(state, id, ctx)?;
                let existing = current
                    .iter()
                    .find(|r| r.validation_index == receipt.validation_index);
                let settled = state.settled_recipe_job_ids.contains(&id);
                if !settled && existing.is_some_and(|r| r != receipt) {
                    return Err(invalid());
                }
                let add = (!settled && existing.is_none()).then_some(receipt);
                let copy = ctx.extend_tick_validation_receipts(current, add, maximum)?;
                let requester = &receipt.requester_agent_id;
                let summary = if !settled
                    && World::product_validation_decision_matches_stack(
                        &receipt.decision,
                        &receipt.stack,
                    ) {
                    Some(rows.prepare(
                        ProductValidationFacts {
                            requester,
                            product_id: &receipt.stack.kind,
                            tradable: receipt.decision.tradable,
                        },
                        maximum,
                        ctx,
                    )?)
                } else {
                    None
                };
                let actor = if !settled && self.agents.build_actor_exists(requester, ctx)? {
                    Some(self.agents.prepare_build_actor(
                        requester,
                        None,
                        self.clock.time(),
                        ctx,
                    )?)
                } else {
                    None
                };
                Ok(HistoryWrite {
                    id,
                    replacement: Replacement::Record(TickPaidRow(copy)),
                    growth: rows.growth(&rows.history.receipts, 1, ctx)?,
                    summary,
                    actor,
                })
            }
            _ => Err(invalid()),
        }
    }

    pub(in super::super) fn install_output_history(&mut self, write: HistoryWrite) {
        let data = &mut self.products;
        let HistoryWrite {
            id,
            replacement,
            growth,
            summary,
            actor,
        } = write;
        match replacement {
            Replacement::Attempt(rows) => {
                growth.apply(&mut data.nodes[0]);
                data.history.attempts.insert(id, rows);
            }
            Replacement::Record(rows) => {
                growth.apply(&mut data.nodes[1]);
                data.history.receipts.insert(id, rows);
            }
        }
        if let Some(summary) = summary {
            data.latest = Some(summary);
        }
        if let Some(actor) = actor {
            actor.apply(&mut self.agents);
        }
    }
}
