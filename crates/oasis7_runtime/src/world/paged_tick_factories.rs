//! Sparse latest Factory durability data for the private ordinary-tick frame.
//!
//! Factories stay borrowed from the canonical World. Only the changed i64 is
//! recorded here; this is one field-family candidate, not a Factory lifecycle
//! or event-publication implementation.
use super::super::read_view::{LatestMapFee, latest, tree_comparisons};
use super::super::{Admitted, ControlPageContext, PagedActionError, Update};
use crate::world::World;
use crate::{DomainEvent, WorldState};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_world_state::state::FactoryState;
use oasis7_world_state::state::factory_durability_projection::{
    FactoryDurabilityProjection, normalized_factory_durability_ppm,
};
use std::collections::BTreeMap;

pub(super) struct FactoryRows<'a> {
    base: &'a World,
    durability: BTreeMap<String, Update<i64>>,
    // The update keys/values above must drop before their physical BTree nodes.
    structure: LatestMapFee,
}

pub(super) struct FactoryRead<'a> {
    factory: &'a FactoryState,
    durability_ppm: i64,
}

impl FactoryRead<'_> {
    pub(super) fn factory(&self) -> &FactoryState {
        self.factory
    }

    pub(super) fn durability_ppm(&self) -> i64 {
        self.durability_ppm
    }

    pub(super) fn projection(&self) -> FactoryDurabilityProjection<'_> {
        FactoryDurabilityProjection::new(self.factory, self.durability_ppm)
    }
}

fn invalid() -> PagedActionError {
    PagedActionError::Invalid("tick factory allocation")
}

fn pay_lookup<C: FnMut() -> bool>(
    count: usize,
    key: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), PagedActionError> {
    let comparisons = tree_comparisons(count, 1)?;
    let bytes = comparisons
        .checked_mul(key.len())
        .and_then(|n| n.checked_mul(2))
        .ok_or_else(invalid)?;
    ctx.charge_work(
        u64::try_from(comparisons).map_err(|_| invalid())?,
        u64::try_from(bytes).map_err(|_| invalid())?,
    )?;
    Ok(())
}

impl<'a> FactoryRows<'a> {
    pub(super) fn new(base: &'a World) -> Self {
        Self {
            base,
            durability: BTreeMap::new(),
            structure: LatestMapFee::default(),
        }
    }

    pub(super) fn projection_base_matches(&self, state: &WorldState) -> bool {
        std::ptr::eq(&self.base.state.factories, &state.factories)
    }

    pub(super) fn read<C: FnMut() -> bool>(
        &self,
        factory_id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<FactoryRead<'_>>, PagedActionError> {
        ctx.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, 0)?;

            // Match the native reducer's outer-key lookup first. Durability
            // overlays cannot create a Factory or repair a mismatched ID.
            pay_lookup(self.base.state.factories.len(), factory_id, ctx)?;
            let Some(factory) = self.base.state.factories.get(factory_id) else {
                return Ok(None);
            };

            pay_lookup(self.durability.len(), factory_id, ctx)?;
            let update = self.durability.get(factory_id);
            if let Some(update) = update {
                if !update.fee.uses_budget(ctx.memory_budget())
                    || !update._key_fee.uses_budget(ctx.memory_budget())
                {
                    return Err(PagedActionError::Invalid("tick factory update pool"));
                }
            }
            Ok(Some(FactoryRead {
                factory,
                durability_ppm: update.map_or(factory.durability_ppm, |value| value.value),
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
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, 0)?;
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

    /// Consume these sparse updates into the full Ready candidate. The source
    /// pointer binds installation to the same canonical factory map; the
    /// owner still performs its complete Ready/source-keyset fence first.
    pub(super) fn prepare<C: FnMut() -> bool>(
        self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedFactoryDurability, PagedActionError> {
        ctx.contribute(|ctx| Self::prepare_inner(self, ctx))
    }

    fn prepare_inner<C: FnMut() -> bool>(
        rows: FactoryRows<'_>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedFactoryDurability, PagedActionError> {
        ctx.qualify_owned_control_allocations()?;
        let validation_visits = rows
            .durability
            .len()
            .checked_mul(2)
            .and_then(|n| {
                n.checked_add(
                    2 * (usize::BITS - rows.durability.len().max(1).leading_zeros()) as usize,
                )
            })
            .and_then(|n| n.checked_add(1))
            .ok_or_else(invalid)?;
        ctx.charge_work(u64::try_from(validation_visits).map_err(|_| invalid())?, 0)?;
        for (factory_id, update) in &rows.durability {
            if !update.fee.uses_budget(ctx.memory_budget())
                || !update._key_fee.uses_budget(ctx.memory_budget())
            {
                return Err(PagedActionError::Invalid(
                    "tick factory prepared update pool",
                ));
            }
            pay_lookup(rows.base.state.factories.len(), factory_id, ctx)?;
            if !rows.base.state.factories.contains_key(factory_id) {
                return Err(PagedActionError::Invalid("tick factory prepared target"));
            }
        }
        // Validation above consumed its own lookups. Separately prepay the
        // future install traversal/get_mut and destruction of both String keys
        // retained in each Update. No Factory child graph is replaced/dropped.
        let count = rows.durability.len();
        let nodes = count
            .checked_mul(4)
            .and_then(|n| n.checked_add(4))
            .ok_or_else(invalid)?;
        let inline = count
            .checked_mul(std::mem::size_of::<(String, Update<i64>)>())
            .ok_or_else(invalid)?;
        ctx.charge_work(nodes as u64, inline as u64)?;
        for (factory_id, update) in &rows.durability {
            pay_lookup(rows.base.state.factories.len(), factory_id, ctx)?;
            ctx.charge_work(
                3,
                factory_id
                    .len()
                    .checked_add(update.key.len())
                    .and_then(|n| n.checked_add(std::mem::size_of::<i64>()))
                    .ok_or_else(invalid)? as u64,
            )?;
        }
        ctx.charge_work(1, 0)?;
        let holder = ctx.memory_budget().reserve(
            std::mem::size_of::<PreparedFactoryDurability>(),
            MemoryClass::Ordinary,
        )?;
        let FactoryRows {
            base,
            durability,
            structure,
        } = rows;
        let source_factories = &base.state.factories as *const BTreeMap<String, FactoryState>;
        Ok(PreparedFactoryDurability {
            source_factories,
            durability,
            structure,
            _holder: holder,
        })
    }
}

/// Sparse numeric field updates ready for the enclosing NativeReady. This
/// does not rebuild the Factory map or claim that Factory lifecycle work is
/// complete.
pub(super) struct PreparedFactoryDurability {
    source_factories: *const BTreeMap<String, FactoryState>,
    durability: BTreeMap<String, Update<i64>>,
    structure: LatestMapFee,
    _holder: MemoryReservation,
}

impl PreparedFactoryDurability {
    pub(super) fn matches_target(&self, world: &World) -> bool {
        std::ptr::eq(self.source_factories, &world.state.factories)
    }

    /// Called only after the enclosing NativeReady has passed all fallible
    /// validation. It performs no allocation or fallible work.
    pub(super) fn install(self, world: &mut World) {
        assert!(
            self.matches_target(world),
            "prepared factory target changed"
        );
        let Self {
            source_factories: _,
            durability,
            structure,
            _holder,
        } = self;
        for (factory_id, update) in &durability {
            let factory = world
                .state
                .factories
                .get_mut(factory_id)
                .expect("prepared Factory durability target");
            factory.durability_ppm = update.value;
        }
        // Actual keys and values are destroyed before their node/holder fees.
        drop(durability);
        drop(structure);
        drop(_holder);
    }
}

#[cfg(test)]
#[path = "paged_tick_factories_tests.rs"]
mod tests;

/// The Vec borrows all Factory graphs; its own physical buffer stays funded
/// through both root serializer passes and state-rotation validation.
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
            ctx.qualify_owned_control_allocations()?;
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
                let read = self.read(id, ctx)?.ok_or(PagedActionError::Invalid(
                    "tick factory projection missing row",
                ))?;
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
