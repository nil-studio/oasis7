//! Bounded FactoryBuilt due snapshot in the actual native queue order.
use super::*;
use crate::world::economy::{
    ProductionQueuePriority, charge_factory_build_priority, factory_build_priority,
};
use oasis7_agent_api::world_action::ResourceKind;
use std::collections::BinaryHeap;

const CAPACITY: PagedActionError = PagedActionError::Invalid("tick due Factory build capacity");
const SOURCE: PagedActionError = PagedActionError::Invalid("tick due Factory build source");

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct DueBuild {
    priority: ProductionQueuePriority,
    ready_at: u64,
    job_id: ActionId,
    outer_id: ActionId,
}

#[derive(Clone, Copy)]
struct DueBuildInputs {
    clock: u64,
    electricity: i64,
    hardware: i64,
}

impl PendingBuildRows<'_> {
    fn due<C: FnMut() -> bool>(
        &self,
        inputs: DueBuildInputs,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReservedValue<Vec<DueBuild>>> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(2, 0)?;
        for (count, nodes) in [
            (self.jobs.len(), self.nodes.as_ref()),
            (self.settled.len(), self.settled_nodes.as_ref()),
        ] {
            if count != 0 && !nodes.is_some_and(|fee| fee.uses_budget(ctx.memory_budget())) {
                return Err(SOURCE);
            }
        }
        let retained = &self.base.pending_factory_builds;
        let count = retained
            .len()
            .checked_add(self.jobs.len())
            .ok_or(CAPACITY)?;
        let bytes = count
            .checked_mul(size_of::<DueBuild>())
            .and_then(|bytes| bytes.checked_add(size_of::<Vec<DueBuild>>()))
            .ok_or(CAPACITY)?;
        if bytes > maximum {
            return Err(CAPACITY);
        }
        ctx.charge_work(count as u64, bytes as u64)?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let mut rows = Vec::with_capacity(count);
        if rows.capacity() != count {
            return Err(CAPACITY);
        }
        for (&outer_id, row) in retained {
            self.take_due(&mut rows, outer_id, row, inputs, ctx)?;
        }
        for (&outer_id, row) in &self.jobs {
            pay_job_lookup(retained.len(), ctx)?;
            if !row.uses_budget(ctx.memory_budget()) || retained.contains_key(&outer_id) {
                return Err(SOURCE);
            }
            self.take_due(&mut rows, outer_id, row, inputs, ctx)?;
        }
        // Heapify + heap sort do not allocate another vector. Each sift
        // visits at most one path of the heap and compares its two children.
        let levels = usize::BITS - rows.len().leading_zeros();
        let comparisons = rows
            .len()
            .checked_mul(levels as usize + 1)
            .and_then(|count| count.checked_mul(8))
            .ok_or(CAPACITY)?;
        let dispatch = rows
            .len()
            .checked_mul(size_of::<DueBuild>())
            .ok_or(CAPACITY)?;
        let compared = comparisons
            .checked_mul(2 * size_of::<DueBuild>())
            .and_then(|bytes| bytes.checked_add(dispatch))
            .ok_or(CAPACITY)?;
        let visits = comparisons.checked_add(rows.len()).ok_or(CAPACITY)?;
        ctx.charge_work(visits as u64, compared as u64)?;
        let rows = BinaryHeap::from(rows).into_sorted_vec();
        Ok(fee.retain(rows))
    }

    fn take_due<C: FnMut() -> bool>(
        &self,
        due: &mut Vec<DueBuild>,
        outer_id: ActionId,
        job: &FactoryBuildJobState,
        inputs: DueBuildInputs,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        ctx.charge_work(1, 2 * size_of::<u64>() as u64)?;
        if job.ready_at > inputs.clock || self.completed(outer_id, ctx)? {
            return Ok(());
        }
        // Hot reads the embedded ID from the original snapshot. A malformed
        // alias could otherwise select a different mutable pending slot.
        if outer_id != job.job_id {
            return Err(PagedActionError::Unsupported(
                "aliased due Factory build ID",
            ));
        }
        charge_factory_build_priority(&job.spec, ctx)?;
        due.push(DueBuild {
            priority: factory_build_priority(&job.spec, inputs.electricity, inputs.hardware),
            ready_at: job.ready_at,
            job_id: job.job_id,
            outer_id,
        });
        Ok(())
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Run only the FactoryBuilt prefix of the native industrial completion
    /// tail. The paid Tick owner keeps all resulting rows private until commit.
    pub(in super::super) fn contribute_due_factory_builds(
        &mut self,
        maximum: usize,
    ) -> Result<usize> {
        let (electricity, hardware) = self.production_balances()?;
        let now = self.clock.time();
        let batch = self.contribute(|ctx| {
            self.pending_builds.due(
                DueBuildInputs {
                    clock: now,
                    electricity,
                    hardware,
                },
                maximum,
                ctx,
            )
        })?;
        for due in batch.iter() {
            if self
                .contribute_factory_built(due.outer_id, maximum)?
                .is_none()
            {
                return self.contribute(|_| {
                    Err(PagedActionError::Invalid(
                        "paid Factory due row disappeared",
                    ))
                });
            }
        }
        self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            Ok(batch.len())
        })
    }

    pub(in super::super) fn production_balances(&self) -> Result<(i64, i64)> {
        let now = self.clock.time();
        {
            let stage = self
                .commands
                .stage
                .as_ref()
                .map(|stage| stage.indexed_state_root_fields(self.control))
                .transpose()?;
            self.contribute(|ctx| {
                ctx.qualify_owned_control_allocations()?;
                ctx.charge_work(4, 0)?;
                let state = &self.base.state;
                if !std::ptr::eq(self.pending_builds.base, state)
                    || !self.materials.projection_base_matches(state)
                    || stage.as_ref().is_some_and(|fields| {
                        fields.now != now || !std::ptr::eq(fields.base, self.base)
                    })
                {
                    return Err(SOURCE);
                }
                let staged = if let Some(stage) = stage {
                    pay_job_lookup(stage.treasury.len(), ctx)?;
                    stage.treasury.get(&ResourceKind::Electricity).copied()
                } else {
                    None
                };
                let detached = self.contracts.detached_treasury_electricity(state, ctx)?;
                if staged.is_some() && detached.is_some() {
                    return Err(PagedActionError::Invalid(
                        "unordered Tick Factory treasury edits",
                    ));
                }
                let electricity = if let Some(electricity) = staged.or(detached) {
                    electricity
                } else {
                    pay_job_lookup(state.resources.len(), ctx)?;
                    state
                        .resources
                        .get(&ResourceKind::Electricity)
                        .copied()
                        .unwrap_or_default()
                };
                let hardware =
                    self.materials
                        .raw_balance(&MaterialLedgerId::World, "hardware_part", ctx)?;
                Ok((electricity, hardware))
            })
        }
    }
}
