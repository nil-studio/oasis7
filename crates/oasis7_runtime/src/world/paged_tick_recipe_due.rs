//! Freeze recipe order after FactoryBuilt and before the first output credit.
use super::{
    TickFrame,
    agents::pay_lookup,
    recipe_rows::{invalid, pay_id_lookup},
};
use crate::{
    ActionId, RecipeJobState,
    world::{
        economy::{self, ProductionQueuePriority},
        paged_actions::PagedActionError,
    },
};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use std::collections::BinaryHeap;

type Result<T> = std::result::Result<T, PagedActionError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct DueRecipe {
    priority: ProductionQueuePriority,
    ready_at: u64,
    pub(super) job_id: ActionId,
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    fn recipe_rank(
        &self,
        job: &RecipeJobState,
        electricity: i64,
        hardware: i64,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ProductionQueuePriority> {
        economy::charge_recipe_priority(job, ctx)?;
        let retained = &self.base.state.product_profiles;
        let edits = &self.transit.industry.products;
        let mut role = None;
        for stack in job.produce.iter().chain(&job.byproducts) {
            pay_lookup(edits.len(), &stack.kind, ctx)?;
            pay_lookup(retained.len(), &stack.kind, ctx)?;
            let profile = if let Some(row) = edits.get(&stack.kind) {
                if !row.0.uses_budget(ctx.memory_budget()) {
                    return Err(invalid());
                }
                Some(&*row.0)
            } else {
                retained.get(&stack.kind)
            };
            if let Some(profile) = profile {
                let tag = &profile.role_tag;
                ctx.charge_work(10, (tag.len() as u64).saturating_mul(10))?;
                if let Some(rank) = economy::production_priority_from_role_tag(tag) {
                    role =
                        Some(role.map_or(rank, |prior: ProductionQueuePriority| prior.min(rank)));
                }
            }
        }
        let mut pressure = false;
        for tag in &job.bottleneck_tags {
            ctx.charge_work(32, (tag.len() as u64).saturating_mul(32))?;
            if self.materials.recipe_stock(tag, ctx)?
                <= economy::bottleneck_low_stock_threshold(tag)
            {
                pressure = true;
                break;
            }
        }
        Ok(economy::recipe_priority(
            job,
            role,
            electricity,
            hardware,
            pressure,
        ))
    }

    pub(super) fn due_recipes(&self, maximum: usize) -> Result<ReservedValue<Vec<DueRecipe>>> {
        let (electricity, hardware) = self.production_balances()?;
        self.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let base = &self.base.state.pending_recipe_jobs;
            let rows = &self.factories.recipes;
            let count = base
                .len()
                .checked_add(rows.pending_len())
                .ok_or_else(invalid)?;
            let bytes = count
                .checked_mul(size_of::<DueRecipe>())
                .and_then(|b| b.checked_add(size_of::<Vec<DueRecipe>>()))
                .filter(|b| *b <= maximum)
                .ok_or_else(invalid)?;
            ctx.charge_work(count as u64, bytes as u64)?;
            let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
            let mut due = Vec::with_capacity(count);
            if due.capacity() != count {
                return Err(invalid());
            }
            let mut binding = None;
            for (&id, job) in base
                .iter()
                .chain(rows.pending_jobs().map(|job| (&job.job_id, job)))
            {
                ctx.charge_work(1, 24)?;
                if job.ready_at > self.clock.time() || rows.terminated(id, ctx)? {
                    continue;
                }
                pay_id_lookup(base.len(), ctx)?;
                let new = rows.pending(id, ctx)?;
                if id != job.job_id
                    || new.is_some() == base.contains_key(&id)
                    || new.is_some_and(|row| !std::ptr::eq(row, job))
                {
                    return Err(invalid());
                }
                // Hot filters before priority and module validation. A restored
                // job with a foreign power grant stays pending without a credit.
                if let Some(expected) = &job.emergency_power_world_binding {
                    if binding.is_none() {
                        binding = Some(super::economic_contracts::world_binding(self.base, ctx)?);
                    }
                    ctx.charge_work(1, expected.len() as u64)?;
                    if binding.as_ref().and_then(Option::as_deref) != Some(expected) {
                        continue;
                    }
                }
                due.push(DueRecipe {
                    priority: self.recipe_rank(job, electricity, hardware, ctx)?,
                    ready_at: job.ready_at,
                    job_id: id,
                });
            }
            let visits = due
                .len()
                .checked_mul(8 * (1 + count.max(1).ilog2() as usize))
                .ok_or_else(invalid)?;
            ctx.charge_work(
                visits as u64,
                visits
                    .checked_mul(2 * size_of::<DueRecipe>())
                    .ok_or_else(invalid)? as u64,
            )?;
            Ok(fee.retain(BinaryHeap::from(due).into_sorted_vec()))
        })
    }
}

impl<'a> super::module_read_view::ModuleReadView<'a> {
    pub(super) fn product_validator<C: FnMut() -> bool>(
        self,
        kind: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<(&'a str, &'a str)>> {
        use crate::World;
        ctx.charge_work(8, (kind.len() as u64).saturating_mul(8))?;
        if let Some(id) = World::builtin_product_module_for_kind(kind)
            && let Some(version) = self.active_version(id, ctx)?
        {
            return Ok(Some((id, version)));
        }
        let mut active = self.iter_active(ctx)?;
        while let Some((id, version)) = active.next(ctx)? {
            ctx.charge_work(
                2,
                (id.len() as u64)
                    .saturating_mul(10)
                    .saturating_add(kind.len() as u64),
            )?;
            if World::product_module_matches(id, kind) {
                return Ok(Some((id, version)));
            }
        }
        Ok(None)
    }
}

#[path = "paged_tick_recipe_output.rs"]
mod output;
pub(super) use output::Validation;
