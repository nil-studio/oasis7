//! Sparse latest Factory durability data for the private ordinary-tick frame.
//!
//! Factories stay borrowed from the canonical World. Only the changed i64 is
//! recorded here; this is one field-family candidate, not a Factory lifecycle
//! or event-publication implementation.
use super::super::read_view::{LatestMapFee, latest};
use super::super::{Admitted, ControlPageContext, PagedActionError, Update};
use super::agents::pay_lookup;
use super::factory_service::ServiceRows;
use crate::world::World;
use crate::{DomainEvent, WorldState};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};
use oasis7_world_state::state::FactoryState;
use oasis7_world_state::state::factory_durability_projection::{
    FactoryDurabilityProjection, normalized_factory_durability_ppm,
};
use std::collections::BTreeMap;

pub(super) struct FactoryRows<'a> {
    pub(super) base: &'a World,
    memory: MemoryBudget,
    durability: BTreeMap<String, Update<i64>>,
    pub(super) service: ServiceRows,
    // The update keys/values above must drop before their physical BTree nodes.
    structure: LatestMapFee,
}

pub(super) struct FactoryRead<'a> {
    factory: &'a FactoryState,
    durability_ppm: i64,
    paused: bool,
}

impl<'a> FactoryRead<'a> {
    pub(super) fn factory(&self) -> &'a FactoryState {
        self.factory
    }

    pub(super) fn durability_ppm(&self) -> i64 {
        self.durability_ppm
    }

    pub(super) fn production_status(&self) -> crate::FactoryProductionStatus {
        if self.paused {
            crate::FactoryProductionStatus::Paused
        } else {
            self.factory.production.status
        }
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
            structure: LatestMapFee::default(),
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
            pay_lookup(self.base.state.factories.len(), factory_id, ctx)?;
            let Some(factory) = self.base.state.factories.get(factory_id) else {
                return Ok(None);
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
                durability_ppm: service
                    .and_then(|service| service.durability())
                    .unwrap_or_else(|| update.map_or(factory.durability_ppm, |value| value.value)),
            }))
        })
    }

    /// Record only the FactoryDurabilityChanged numeric field. The source
    /// event is already DATA from its caller; this method neither selects nor
    /// authorizes an action and does not publish the event.
    pub(super) fn contribute_durability_event<C: FnMut() -> bool>(
        &mut self,
        event: &DomainEvent,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool, PagedActionError> {
        ctx.contribute(|ctx| {
            self.qualify(ctx)?;
            let (factory_id, durability_ppm) = match event {
                DomainEvent::FactoryDurabilityChanged {
                    factory_id,
                    durability_ppm,
                    ..
                } => (factory_id.as_str(), *durability_ppm),
                _ => return Ok(false),
            };

            // Preserve the original reducer's lookup-by-event-ID and silent
            // missing-Factory behavior before constructing any update.
            pay_lookup(self.base.state.factories.len(), factory_id, ctx)?;
            if !self.base.state.factories.contains_key(factory_id) {
                return Ok(false);
            }

            let value = normalized_factory_durability_ppm(durability_ppm);
            let value_fee = ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?;
            let update = Update::new(factory_id, Admitted::new(value, value_fee), ctx)?;
            latest(&mut self.durability, &mut self.structure, update, ctx)?;
            Ok(true)
        })
    }
}

/// Borrowed rows for the paid batch and the eventual Tick projection.
pub(super) struct BorrowedTickFactories<'a> {
    pub(super) rows: Vec<oasis7_world_state::state::TickFactoryFields<'a>>,
    _fee: MemoryReservation,
}
impl FactoryRows<'_> {
    pub(super) fn projection<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<BorrowedTickFactories<'_>, PagedActionError> {
        ctx.contribute(|ctx| {
            self.qualify(ctx)?;
            let count = self.base.state.factories.len();
            let bytes = count
                .checked_mul(std::mem::size_of::<
                    oasis7_world_state::state::TickFactoryFields<'_>,
                >())
                .ok_or_else(invalid)?;
            let total = bytes
                .checked_add(std::mem::size_of::<BorrowedTickFactories<'_>>())
                .ok_or_else(invalid)?;
            ctx.charge_work(count as u64 + 2, total as u64)?;
            let fee = ctx.memory_budget().reserve(total, MemoryClass::Ordinary)?;
            let mut rows = Vec::with_capacity(count);
            if rows.capacity() != count {
                return Err(invalid());
            }
            for id in self.base.state.factories.keys() {
                let Some(read) = self.read(id, ctx)? else {
                    continue;
                };
                ctx.charge_work(
                    1,
                    std::mem::size_of::<oasis7_world_state::state::TickFactoryFields<'_>>() as u64,
                )?;
                rows.push(oasis7_world_state::state::TickFactoryFields {
                    id,
                    factory: read.factory,
                    durability_ppm: read.durability_ppm,
                });
            }
            Ok(BorrowedTickFactories { rows, _fee: fee })
        })
    }
}

#[cfg(test)]
#[path = "paged_tick_factories_tests.rs"]
mod tests;
