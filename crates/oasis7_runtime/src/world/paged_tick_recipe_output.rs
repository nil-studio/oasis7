//! Resolve one output at a time. A subscriber of the preceding output can
//! advance delivery or replace the next validator.
use super::*;
use crate::{
    ProductValidationAttemptV1, ProductValidationDeliveryCursor, ProductValidationReceiptV1, World,
    WorldError,
    world::{
        economy_product_validation::ValidationRecovery, effect_event_stage::StageError,
        paid_diagnostic,
    },
};

#[derive(Debug)]
pub(in super::super) enum Validation<'a> {
    NoModule,
    Invoke {
        module: &'a str,
        version: &'a str,
        seed: u64,
    },
    Interrupted(&'a ProductValidationAttemptV1),
    Rejected(&'a ProductValidationReceiptV1),
    Resume(&'a ProductValidationReceiptV1, ValidationRecovery),
}

fn recovery<C: FnMut() -> bool>(
    world: &World,
    receipt: &ProductValidationReceiptV1,
    cursor: &ProductValidationDeliveryCursor,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ValidationRecovery> {
    let decision = &receipt.decision;
    let entries = decision
        .notes
        .len()
        .checked_add(decision.quality_levels.len())
        .ok_or_else(invalid)?;
    ctx.charge_work(entries as u64, 0)?;
    let mut bytes = size_of::<crate::WorldEvent>()
        .checked_add(512)
        .ok_or_else(invalid)?;
    for part in [
        &receipt.module_id,
        &receipt.requester_agent_id,
        &receipt.stack.kind,
        &decision.product_id,
    ]
    .into_iter()
    .chain(&decision.notes)
    .chain(&decision.quality_levels)
    .chain(&receipt.failure_detail)
    {
        bytes = bytes
            .checked_add(part.len())
            .and_then(|n| n.checked_add(size_of::<String>()))
            .ok_or_else(invalid)?;
    }
    // Both comparisons are bounded by the expected graph. Include the two
    // era scans and charged-trace lookups, even if the cursor already covers them.
    let visits = world
        .journal
        .events
        .len()
        .checked_mul(8)
        .and_then(|n| n.checked_add(2))
        .ok_or_else(invalid)?;
    let work = visits
        .checked_mul(entries.checked_add(2).ok_or_else(invalid)?)
        .ok_or_else(invalid)?;
    ctx.charge_work(
        work as u64,
        visits.checked_mul(bytes).ok_or_else(invalid)? as u64,
    )?;
    if maximum < 512 {
        return Err(invalid());
    }
    let _trace = ctx.memory_budget().reserve(512, MemoryClass::Ordinary)?;
    Ok(world.product_validation_recovery(receipt, cursor))
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(in super::super) fn recipe_validation(
        &self,
        due: &DueRecipe,
        index: usize,
        cursor: &ProductValidationDeliveryCursor,
        maximum: usize,
    ) -> Result<Validation<'_>> {
        self.contribute(|ctx| self.read_validation(due, index, cursor, maximum, ctx))
    }

    fn read_validation(
        &self,
        due: &DueRecipe,
        index: usize,
        cursor: &ProductValidationDeliveryCursor,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Validation<'_>> {
        ctx.qualify_owned_control_allocations()?;
        let state = &self.base.state;
        let id = due.job_id;
        pay_id_lookup(state.pending_recipe_jobs.len(), ctx)?;
        let job = self
            .factories
            .recipes
            .pending(id, ctx)?
            .or_else(|| state.pending_recipe_jobs.get(&id))
            .ok_or_else(invalid)?;
        if job.job_id != id || job.ready_at != due.ready_at || job.ready_at > self.clock.time() {
            return Err(invalid());
        }
        let stack = job
            .produce
            .get(index)
            .or_else(|| job.byproducts.get(index.checked_sub(job.produce.len())?))
            .ok_or_else(invalid)?;
        let key = Some(index as u32);
        let actor = &job.requester_agent_id;
        pay_id_lookup(state.product_validation_receipts.len(), ctx)?;
        let receipts = state
            .product_validation_receipts
            .get(&id)
            .map_or(&[][..], Vec::as_slice);
        ctx.charge_work(
            receipts.len() as u64,
            std::mem::size_of_val(receipts) as u64,
        )?;
        let receipt = receipts.iter().find(|row| row.validation_index == key);
        let identity = actor
            .len()
            .checked_add(stack.kind.len())
            .and_then(|n| n.checked_add(32))
            .ok_or_else(invalid)?;
        ctx.charge_work(3, identity as u64)?;
        if receipt.is_some_and(|r| r.requester_agent_id != *actor || r.stack != *stack) {
            return Err(conflict(
                format_args!(
                    "product validation receipt conflicts with job: job_id={id} index={key:?}"
                ),
                maximum,
                ctx,
            )?);
        }
        pay_id_lookup(state.product_validation_attempts.len(), ctx)?;
        let attempts = state
            .product_validation_attempts
            .get(&id)
            .map_or(&[][..], Vec::as_slice);
        ctx.charge_work(
            attempts.len() as u64,
            std::mem::size_of_val(attempts) as u64,
        )?;
        let attempt = attempts.iter().find(|row| row.validation_index == key);
        let width = identity
            .checked_add(receipt.map_or(0, |r| r.module_id.len()))
            .ok_or_else(invalid)?;
        ctx.charge_work(4, width as u64)?;
        if attempt.is_some_and(|a| {
            a.requester_agent_id != *actor
                || a.stack != *stack
                || receipt.is_some_and(|r| a.module_id != r.module_id)
        }) {
            return Err(conflict(
                format_args!(
                    "product validation attempt conflicts with job or receipt: job_id={id} index={key:?}"
                ),
                maximum,
                ctx,
            )?);
        }
        if let Some(receipt) = receipt {
            ctx.charge_work(1, stack.kind.len() as u64)?;
            if !World::product_validation_decision_matches_stack(&receipt.decision, stack) {
                return Ok(Validation::Rejected(receipt));
            }
            return Ok(Validation::Resume(
                receipt,
                recovery(self.base, receipt, cursor, maximum, ctx)?,
            ));
        }
        if let Some(attempt) = attempt {
            return Ok(Validation::Interrupted(attempt));
        }
        let Some((module, version)) = self.modules.view().product_validator(&stack.kind, ctx)?
        else {
            return Ok(Validation::NoModule);
        };
        Ok(Validation::Invoke {
            module,
            version,
            seed: id
                .wrapping_mul(1_000_003)
                .wrapping_add(index as u64)
                .wrapping_add(self.clock.time()),
        })
    }
}

fn conflict<C: FnMut() -> bool>(
    message: std::fmt::Arguments<'_>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<PagedActionError> {
    let (reason, fee) = paid_diagnostic::prepare(
        message,
        size_of::<WorldError>(),
        maximum,
        "recipe receipt conflict",
        ctx,
    )?;
    Ok(StageError::PaidWorld {
        error: WorldError::ResourceBalanceInvalid { reason },
        _fee: fee,
    }
    .into())
}
