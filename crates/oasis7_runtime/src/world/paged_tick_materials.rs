//! Funded material normalization and latest-ledger reads in the ordinary Tick.
use crate::world::paged_actions::PagedActionError;
use crate::{DomainEvent, WorldState};
use oasis7_agent_api::world_action::MaterialLedgerId;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};
use oasis7_world_state::control_page_cbor::{ControlPageContext, OwnedTickNormalizedMaterials};
use oasis7_world_state::state::{TickMaterialCellEdit, TickMaterialLedgerEdits};
use std::{collections::BTreeMap, mem::size_of};
#[path = "paged_tick_build_materials.rs"]
mod build_materials;
pub(super) use build_materials::PreparedBuildMaterials;
#[path = "paged_tick_economy_inputs.rs"]
mod economy_inputs;
#[path = "paged_tick_transit_materials.rs"]
mod transit_materials;
pub(super) use transit_materials::PreparedTransitMaterials;

type Balances = BTreeMap<String, i64>;
type Ledgers = BTreeMap<MaterialLedgerId, Balances>;
type AmountEdits = BTreeMap<String, TickMaterialCellEdit>;
type Result<T> = std::result::Result<T, PagedActionError>;
fn invalid() -> PagedActionError {
    PagedActionError::Invalid("tick material arithmetic")
}
fn add(a: usize, b: usize) -> Result<usize> {
    a.checked_add(b).ok_or_else(invalid)
}
fn mul(a: usize, b: usize) -> Result<usize> {
    a.checked_mul(b).ok_or_else(invalid)
}
fn amount(n: usize) -> Result<u64> {
    u64::try_from(n).map_err(|_| invalid())
}

// Pre-admit the later concrete String/i64 tree destruction from real O(1)
// metadata. String drop frees its allocation without inspecting text contents.
// This is Work, not a reservation or a claim about pre-existing Hot funding.
fn pay_old_balances_drop<C: FnMut() -> bool>(
    source: &Balances,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    ctx.charge_work(1, 0)?;
    let count = source.len();
    let height = (usize::BITS - count.max(1).leading_zeros()) as usize;
    let visits = add(add(mul(count, 3)?, mul(height, 2)?)?, 2)?;
    let bytes = oasis7_proto::memory_budget::requested_btree_bytes::<String, i64>(count.max(1))
        .ok_or_else(invalid)?;
    ctx.charge_work(amount(visits)?, amount(bytes)?)?;
    Ok(())
}

pub(in crate::world) struct MaterialRows<'a> {
    base_ledgers: &'a Ledgers,
    base_compatibility: &'a Balances,
    latest: Option<OwnedTickNormalizedMaterials>,
    sparse: transit_materials::SparseMaterials,
    memory: MemoryBudget,
}
impl<'a> MaterialRows<'a> {
    /// The real current two fields are explicit inputs. Later publications
    /// must read this latest view, rather than resolving an implicit World.
    pub(super) fn new(state: &'a WorldState, memory: &MemoryBudget) -> Self {
        Self {
            base_ledgers: &state.material_ledgers,
            base_compatibility: &state.materials,
            latest: None,
            sparse: transit_materials::SparseMaterials::default(),
            memory: memory.clone(),
        }
    }
    pub(super) fn projection_base_matches(&self, state: &WorldState) -> bool {
        std::ptr::eq(self.base_ledgers, &state.material_ledgers)
            && std::ptr::eq(self.base_compatibility, &state.materials)
    }
    pub(super) fn uses_sparse_projection<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool> {
        self.qualify(ctx)?;
        Ok(self.sparse.normalized() || self.sparse.has_edits())
    }

    pub(super) fn projection<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<(&Balances, &Balances)>> {
        ctx.contribute(|ctx| {
            self.qualify(ctx)?;
            if self.sparse.normalized() {
                // A World-cell edit is serialized by the sparse projection.
                if self
                    .sparse
                    .lookup(&MaterialLedgerId::World, ctx)?
                    .is_some_and(|row| !row.is_empty())
                {
                    return Ok(None);
                }
                let world = self.normalized_world_base(ctx)?;
                return Ok(Some((world, world)));
            }
            Ok(self
                .latest
                .as_ref()
                .map(|value| (value.materials(), value.world_materials())))
        })
    }

    pub(super) fn compatibility<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<&Balances> {
        ctx.contribute(|ctx| {
            self.qualify(ctx)?;
            Ok(self.latest.as_ref().map_or(
                self.base_compatibility,
                OwnedTickNormalizedMaterials::materials,
            ))
        })
    }
    pub(super) fn ledger<C: FnMut() -> bool>(
        &self,
        id: &MaterialLedgerId,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&Balances>> {
        ctx.contribute(|ctx| {
            self.qualify(ctx)?;
            if let (MaterialLedgerId::World, Some(latest)) = (id, &self.latest) {
                return Ok(Some(latest.world_materials()));
            }
            build_materials::pay_ledger_lookup(self.base_ledgers.len(), id, ctx)?;
            Ok(self.base_ledgers.get(id))
        })
    }

    fn normalized_world_base<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<&Balances> {
        let world = self.ledger(&MaterialLedgerId::World, ctx)?;
        if let Some(world) = world.filter(|balances| !balances.is_empty()) {
            return Ok(world);
        }
        self.compatibility(ctx)
    }

    fn qualify<C: FnMut() -> bool>(&self, ctx: &mut ControlPageContext<'_, C>) -> Result<()> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(1, 0)?;
        if !self.memory.same_pool(ctx.memory_budget())
            || self
                .latest
                .as_ref()
                .is_some_and(|value| !value.uses_budget(ctx.memory_budget()))
        {
            return Err(PagedActionError::Invalid("tick material source pool"));
        }
        self.sparse.qualify(ctx.memory_budget())
    }
    /// The original Industry durability reducer normalizes both material
    /// fields even when its outer-key Factory lookup will be a no-op.
    /// This prepares DATA only, before the enclosing event capacity gate.
    pub(super) fn prepare_factory_depreciation_body<'row, C: FnMut() -> bool>(
        &'row mut self,
        event: &DomainEvent,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedMaterialNormalization<'row, 'a>> {
        ctx.contribute(move |ctx| {
            ctx.charge_work(1, 0)?;
            if !matches!(event, DomainEvent::FactoryDurabilityChanged { .. }) {
                return Err(PagedActionError::Invalid("tick factory material domain"));
            }
            self.prepare_normalization(maximum, ctx)
        })
    }

    /// Module instance preparation selects/clones normalized World materials
    /// after fee and instance validation, before rollback identity/freeze work.
    /// The enclosing publisher preserves that ordering and owns acceptance.
    pub(super) fn prepare_module_instance_event<'row, C: FnMut() -> bool>(
        &'row mut self,
        event: &DomainEvent,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedMaterialNormalization<'row, 'a>> {
        ctx.contribute(move |ctx| {
            ctx.charge_work(1, 0)?;
            if !matches!(
                event,
                DomainEvent::ModuleInstalled { .. }
                    | DomainEvent::ModuleUpgraded { .. }
                    | DomainEvent::ModuleRollbackApplied { .. }
            ) {
                return Err(PagedActionError::Invalid(
                    "tick module instance material domain",
                ));
            }
            self.prepare_normalization(maximum, ctx)
        })
    }

    pub(super) fn prepare_normalization<'row, C: FnMut() -> bool>(
        &'row mut self,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedMaterialNormalization<'row, 'a>> {
        ctx.contribute(move |ctx| {
            self.qualify(ctx)?;
            ctx.charge_work(1, size_of::<PreparedMaterialNormalization<'_, '_>>() as u64)?;
            let holder = ctx.memory_budget().reserve(
                size_of::<PreparedMaterialNormalization<'_, '_>>(),
                MemoryClass::Ordinary,
            )?;
            if self.sparse.normalized() {
                return Ok(PreparedMaterialNormalization {
                    next: None,
                    target: self,
                    _holder: holder,
                });
            }
            let world = self.ledger(&MaterialLedgerId::world(), ctx)?;
            let compatibility = self.compatibility(ctx)?;
            let next = ctx.construct_tick_normalized_materials(world, compatibility, maximum)?;
            // The old candidate is another pair of real maps. Its later
            // destruction is independent of the new selected-source clone.
            if let Some(old) = &self.latest {
                pay_old_balances_drop(old.materials(), ctx)?;
                pay_old_balances_drop(old.world_materials(), ctx)?;
            }
            Ok(PreparedMaterialNormalization {
                next: Some(next),
                target: self,
                _holder: holder,
            })
        })
    }
}

/// The complete new graph precedes its temporary holder reservation. Dropping
/// this plan leaves the borrowed latest candidate unchanged and funded.
pub(in crate::world) struct PreparedMaterialNormalization<'row, 'source> {
    next: Option<OwnedTickNormalizedMaterials>,
    target: &'row mut MaterialRows<'source>,
    _holder: MemoryReservation,
}
impl PreparedMaterialNormalization<'_, '_> {
    /// Call after the actual event capacity gate. This uses only previously
    /// admitted ownership moves/destruction: no context loan, allocation,
    /// fallible operation, pool check or graph clone occurs here.
    pub(in crate::world) fn apply(self) {
        let Self {
            _holder,
            target,
            next,
        } = self;
        if let Some(next) = next {
            target.latest = Some(next);
        }
        drop(_holder);
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_tick_materials_tests.rs"]
mod tests;

impl MaterialRows<'_> {
    /// A bottleneck is measured across raw ledgers, including debt. World
    /// compatibility only becomes a ledger after normalization.
    pub(super) fn recipe_stock<C: FnMut() -> bool>(
        &self,
        kind: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<i64> {
        use build_materials::pay_ledger_lookup;
        let (world, edits) = self.transit_projection(ctx)?;
        let mut total = 0i64;
        let mut include =
            |id: &MaterialLedgerId, ctx: &mut ControlPageContext<'_, C>| -> Result<()> {
                total = total
                    .checked_add(self.raw_balance(id, kind, ctx)?)
                    .ok_or_else(invalid)?;
                Ok(())
            };
        ctx.charge_work(add(self.base_ledgers.len(), edits.len())? as u64 + 2, 0)?;
        for id in self.base_ledgers.keys() {
            include(id, ctx)?;
        }
        for id in edits.keys() {
            pay_ledger_lookup(self.base_ledgers.len(), id, ctx)?;
            if !self.base_ledgers.contains_key(id) {
                include(id, ctx)?;
            }
        }
        let id = MaterialLedgerId::World;
        pay_ledger_lookup(self.base_ledgers.len(), &id, ctx)?;
        pay_ledger_lookup(edits.len(), &id, ctx)?;
        if world.is_some() && !self.base_ledgers.contains_key(&id) && !edits.contains_key(&id) {
            include(&id, ctx)?;
        }
        Ok(total)
    }
}
