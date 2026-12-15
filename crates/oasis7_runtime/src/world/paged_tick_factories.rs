//! Sparse latest Factory durability data for the private ordinary-tick frame.
//!
//! Factories stay borrowed from the canonical World. Only the changed i64 is
//! recorded here; this is one field-family candidate, not a Factory lifecycle
//! or event-publication implementation.
use super::super::{Admitted, ControlPageContext, PagedActionError, Update};
use super::agents::pay_lookup;
use super::build_factory::MapGrowth;
use super::factory_service::ServiceRows;
use super::recipe_rows::{RecipeProduction, RecipeRows};
use crate::world::World;
use crate::{DomainEvent, WorldState};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};
use oasis7_world_state::state::factory_durability_projection::{
    FactoryDurabilityProjection, TickProductionFollowup, normalized_factory_durability_ppm,
};
use oasis7_world_state::state::{
    FactoryBuildPowerObligationV1, FactoryRecycleReceiptV1, FactoryState, TickFactoryFields,
};
use std::collections::BTreeMap;

// dark: #8600
#[path = "paged_tick_factory_built_rows.rs"]
mod built_rows;
pub(super) use built_rows::{FactoryBuiltRows, PreparedFactoryBuiltRows};

pub(super) struct FactoryRows<'a> {
    pub(super) base: &'a World,
    memory: MemoryBudget,
    durability: BTreeMap<String, Update<i64>>,
    pub(super) service: ServiceRows,
    pub(super) recipes: RecipeRows,
    pub(super) built: FactoryBuiltRows,
    // The update keys/values above must drop before their physical BTree nodes.
    structure: Option<MemoryReservation>,
}

pub(super) struct FactoryRead<'a> {
    factory: &'a FactoryState,
    durability_ppm: i64,
    paused: bool,
    followup: TickProductionFollowup<'a>,
    recipe: Option<RecipeProduction>,
}

impl<'a> FactoryRead<'a> {
    pub(super) fn factory(&self) -> &'a FactoryState {
        self.factory
    }

    pub(super) fn durability_ppm(&self) -> i64 {
        self.durability_ppm
    }

    pub(super) fn production_status(&self) -> crate::FactoryProductionStatus {
        if self.recipe.is_some() {
            crate::FactoryProductionStatus::Running
        } else if self.paused {
            crate::FactoryProductionStatus::Paused
        } else if self.followup.blocked.is_some() {
            crate::FactoryProductionStatus::Blocked
        } else {
            self.factory.production.status
        }
    }

    pub(super) fn stable_history_cleared(&self) -> bool {
        self.paused || self.followup.blocked.is_some()
    }

    pub(super) fn blocker_history(&self) -> (Option<u64>, Option<&'a str>, Option<&'a str>) {
        let base = &self.factory.production;
        let block = self.followup.blocked;
        let at = block.map(|row| row.at).or(base.last_blocked_at);
        if self.paused || self.followup.resumed_at.is_some() {
            (at, None, None)
        } else if let Some(block) = block {
            (at, Some(block.kind), Some(block.detail))
        } else {
            (
                at,
                base.current_blocker_kind.as_deref(),
                base.current_blocker_detail.as_deref(),
            )
        }
    }

    pub(super) fn recipe_production(&self) -> Option<RecipeProduction> {
        self.recipe
    }

    pub(super) fn active_jobs(&self) -> u16 {
        self.recipe
            .map_or(self.factory.production.active_jobs, |recipe| {
                recipe.active_jobs
            })
    }

    pub(super) fn projection(&self) -> FactoryDurabilityProjection<'_> {
        FactoryDurabilityProjection::new(self.factory, self.durability_ppm)
    }
}

fn invalid() -> PagedActionError {
    PagedActionError::Invalid("tick factory allocation")
}

impl<'a> FactoryRows<'a> {
    pub(super) fn new(base: &'a World, memory: &MemoryBudget) -> Self {
        Self {
            base,
            memory: memory.clone(),
            durability: BTreeMap::new(),
            service: ServiceRows::default(),
            recipes: RecipeRows::default(),
            built: FactoryBuiltRows::default(),
            structure: None,
        }
    }

    pub(super) fn projection_base_matches(&self, state: &WorldState) -> bool {
        std::ptr::eq(&self.base.state.factories, &state.factories)
    }

    pub(super) fn qualify<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(1, 0)?;
        if !self.memory.same_pool(ctx.memory_budget()) {
            return Err(PagedActionError::Invalid("tick factory source pool"));
        }
        Ok(())
    }

    pub(super) fn read<C: FnMut() -> bool>(
        &self,
        factory_id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<FactoryRead<'_>>, PagedActionError> {
        ctx.contribute(|ctx| {
            self.qualify(ctx)?;
            let service = self.service.get(factory_id, ctx)?;
            if service.is_some_and(|service| service.retired()) {
                return Ok(None);
            }

            // Match the native reducer's outer-key lookup first. Durability
            // overlays cannot create a Factory or repair a mismatched ID.
            let factory = if let Some(row) = self.recipes.terminal_factory(factory_id, ctx)? {
                row
            } else if let Some(row) = self.built.factory(factory_id, ctx)? {
                row
            } else {
                pay_lookup(self.base.state.factories.len(), factory_id, ctx)?;
                let Some(factory) = self.base.state.factories.get(factory_id) else {
                    return Ok(None);
                };
                factory
            };

            pay_lookup(self.durability.len(), factory_id, ctx)?;
            let update = self.durability.get(factory_id);
            if let Some(update) = update
                && (!update.fee.uses_budget(ctx.memory_budget())
                    || !update._key_fee.uses_budget(ctx.memory_budget()))
            {
                return Err(PagedActionError::Invalid("tick factory update pool"));
            }
            Ok(Some(FactoryRead {
                factory,
                paused: service.is_some_and(|row| row.paused()),
                followup: service.map(|row| row.followup()).unwrap_or_default(),
                recipe: self.recipes.production(factory_id, ctx)?,
                durability_ppm: update.map_or(factory.durability_ppm, |value| value.value),
            }))
        })
    }

    pub(super) fn industrial_factory<'r, C: FnMut() -> bool>(
        &'r self,
        id: &'r str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<TickFactoryFields<'r>>, PagedActionError> {
        if self.service_retired(id, ctx)? {
            return Ok(None);
        }
        let Some(read) = self.read(id, ctx)? else {
            return Ok(None);
        };
        let recipe_start = read
            .recipe_production()
            .map(|production| self.recipes.project_production(id, production, ctx))
            .transpose()?;
        Ok(Some(TickFactoryFields {
            terminal: None,
            id,
            factory: read.factory,
            durability_ppm: read.durability_ppm,
            paused: read.paused,
            followup: read.followup,
            recipe_start,
        }))
    }
    /// Prepay the one latest durability field for either maintenance or wear.
    pub(super) fn prepare_durability<C: FnMut() -> bool>(
        &self,
        factory_id: &str,
        value: i64,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedFactoryDurability, PagedActionError> {
        self.qualify(ctx)?;
        pay_lookup(self.durability.len(), factory_id, ctx)?;
        let old = self.durability.get(factory_id);
        if old.is_some_and(|old| {
            !old.fee.uses_budget(ctx.memory_budget())
                || !old._key_fee.uses_budget(ctx.memory_budget())
        }) {
            return Err(PagedActionError::Invalid("tick factory update pool"));
        }
        let count = self
            .durability
            .len()
            .checked_add(usize::from(old.is_none()))
            .ok_or_else(invalid)?;
        pay_lookup(count, factory_id, ctx)?;
        pay_lookup(count, factory_id, ctx)?;
        let growth =
            MapGrowth::prepare::<String, Update<i64>, _>(count, self.structure.as_ref(), ctx)?;
        let fee = ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?;
        let update = Update::new(factory_id, Admitted::new(value, fee), ctx)?;
        Ok(PreparedFactoryDurability { update, growth })
    }

    pub(super) fn prepare_durability_event<C: FnMut() -> bool>(
        &self,
        event: &DomainEvent,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<PreparedFactoryDurability>, PagedActionError> {
        self.qualify(ctx)?;
        let DomainEvent::FactoryDurabilityChanged {
            factory_id,
            durability_ppm,
            ..
        } = event
        else {
            return Ok(None);
        };
        // The native event uses the outer key and leaves missing or retired rows alone.
        if self
            .service
            .get(factory_id, ctx)?
            .is_some_and(|row| row.retired())
        {
            return Ok(None);
        }
        pay_lookup(self.base.state.factories.len(), factory_id, ctx)?;
        if !self.base.state.factories.contains_key(factory_id.as_str()) {
            return Ok(None);
        }
        self.prepare_durability(
            factory_id,
            normalized_factory_durability_ppm(*durability_ppm),
            ctx,
        )
        .map(Some)
    }

    #[cfg(test)]
    pub(super) fn contribute_durability_event<C: FnMut() -> bool>(
        &mut self,
        event: &DomainEvent,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool, PagedActionError> {
        let update = ctx.contribute(|ctx| self.prepare_durability_event(event, ctx))?;
        let Some(update) = update else {
            return Ok(false);
        };
        update.apply(self);
        Ok(true)
    }
}

pub(super) struct PreparedFactoryDurability {
    update: Update<i64>,
    growth: MapGrowth,
}

impl PreparedFactoryDurability {
    pub(super) fn apply(self, rows: &mut FactoryRows<'_>) {
        let Self { mut update, growth } = self;
        growth.apply(&mut rows.structure);
        drop(rows.durability.remove_entry(&update.key));
        let key = std::mem::take(&mut update.key);
        rows.durability.insert(key, update);
    }
}

/// Borrowed rows for the paid batch and the eventual Tick projection.
pub(super) struct BorrowedTickFactories<'a> {
    pub(super) rows: Vec<TickFactoryFields<'a>>,
    pub(super) receipts: Vec<(&'a str, &'a FactoryBuildPowerObligationV1)>,
    pub(super) recycled: Vec<(&'a str, &'a FactoryRecycleReceiptV1)>,
    pub(super) completed: usize,
    pub(super) progress: Option<(crate::IndustryStage, u64)>,
    _fee: MemoryReservation,
}
impl FactoryRows<'_> {
    pub(super) fn projection<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<BorrowedTickFactories<'_>, PagedActionError> {
        ctx.contribute(|ctx| {
            self.qualify(ctx)?;
            let completed = self.built.len();
            let services = self.service.len();
            let count = self
                .base
                .state
                .factories
                .len()
                .checked_add(completed)
                .ok_or_else(invalid)?;
            let bytes =
                count
                    .checked_mul(std::mem::size_of::<TickFactoryFields<'_>>())
                    .and_then(|bytes| {
                        bytes.checked_add(completed.checked_mul(std::mem::size_of::<(
                            &str,
                            &FactoryBuildPowerObligationV1,
                        )>())?)
                    })
                    .ok_or_else(invalid)?;
            let bytes = bytes
                .checked_add(
                    services
                        .checked_mul(std::mem::size_of::<(&str, &FactoryRecycleReceiptV1)>())
                        .ok_or_else(invalid)?,
                )
                .ok_or_else(invalid)?;
            let total = bytes
                .checked_add(std::mem::size_of::<BorrowedTickFactories<'_>>())
                .ok_or_else(invalid)?;
            ctx.charge_work(count as u64 + 2, total as u64)?;
            let fee = ctx.memory_budget().reserve(total, MemoryClass::Ordinary)?;
            let mut rows = Vec::with_capacity(count);
            let mut receipts = Vec::with_capacity(completed);
            let mut recycled = Vec::with_capacity(services);
            if recycled.capacity() != services
                || rows.capacity() != count
                || receipts.capacity() != completed
            {
                return Err(invalid());
            }
            let mut retained = self.base.state.factories.keys().peekable();
            let mut built = self.built.projection_keys(ctx)?.peekable();
            while let Some((id, newly_built)) = next_factory(&mut retained, &mut built, ctx)? {
                if newly_built && let Some(receipt) = self.built.receipt(id, ctx)? {
                    receipts.push((id.as_str(), receipt));
                }
                let Some(read) = self.read(id, ctx)? else {
                    let receipt = self
                        .service
                        .get(id, ctx)?
                        .and_then(|row| row.recycle_receipt())
                        .ok_or_else(invalid)?;
                    recycled.push((id.as_str(), receipt));
                    continue;
                };
                ctx.charge_work(1, std::mem::size_of::<TickFactoryFields<'_>>() as u64)?;
                let recipe_start = read
                    .recipe_production()
                    .map(|production| self.recipes.project_production(id, production, ctx))
                    .transpose()?;
                // Keep the retained identity witness. A terminal job changes production only.
                let terminal = self.recipes.terminal_factory(id, ctx)?;
                let factory = if terminal.is_some() && !newly_built {
                    pay_lookup(self.base.state.factories.len(), id, ctx)?;
                    self.base.state.factories.get(id).ok_or_else(invalid)?
                } else {
                    read.factory
                };
                rows.push(TickFactoryFields {
                    id,
                    factory,
                    terminal: terminal.map(|row| &row.production),
                    durability_ppm: read.durability_ppm,
                    paused: read.paused,
                    followup: read.followup,
                    recipe_start,
                });
            }
            Ok(BorrowedTickFactories {
                rows,
                receipts,
                recycled,
                completed,
                progress: (completed != 0)
                    .then(|| self.industry_stage_update())
                    .flatten(),
                _fee: fee,
            })
        })
    }
}

fn next_factory<'a, C: FnMut() -> bool>(
    retained: &mut std::iter::Peekable<impl Iterator<Item = &'a String>>,
    built: &mut std::iter::Peekable<impl Iterator<Item = &'a String>>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<(&'a String, bool)>, PagedActionError> {
    let Some(after) = built.peek() else {
        return Ok(retained.next().map(|id| (id, false)));
    };
    let Some(before) = retained.peek() else {
        return Ok(built.next().map(|id| (id, true)));
    };
    ctx.charge_work(
        1,
        (before.len() as u64)
            .checked_add(after.len() as u64)
            .ok_or_else(invalid)?,
    )?;
    match before.cmp(after) {
        std::cmp::Ordering::Less => Ok(retained.next().map(|id| (id, false))),
        std::cmp::Ordering::Greater => Ok(built.next().map(|id| (id, true))),
        std::cmp::Ordering::Equal => Err(PagedActionError::Invalid("duplicate Tick Factory key")),
    }
}

#[cfg(test)]
#[path = "paged_tick_factories_tests.rs"]
mod tests;
