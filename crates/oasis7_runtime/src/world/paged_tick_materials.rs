//! Native material normalization at the ordinary Core publication boundary.
//! This private DATA candidate is neither action admission nor publication.
use crate::world::paged_actions::PagedActionError;
use crate::{DomainEvent, WorldState};
use oasis7_agent_api::world_action::MaterialLedgerId;
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_world_state::control_page_cbor::{ControlPageContext, OwnedTickNormalizedMaterials};
use std::{collections::BTreeMap, mem::size_of};
type Balances = BTreeMap<String, i64>;
type Ledgers = BTreeMap<MaterialLedgerId, Balances>;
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
}
impl<'a> MaterialRows<'a> {
    /// The real current two fields are explicit inputs. Later publications
    /// must read this latest view, rather than resolving an implicit World.
    pub(in crate::world) fn new(ledgers: &'a Ledgers, compatibility: &'a Balances) -> Self {
        Self {
            base_ledgers: ledgers,
            base_compatibility: compatibility,
            latest: None,
        }
    }
    pub(super) fn projection_base_matches(&self, state: &WorldState) -> bool {
        std::ptr::eq(self.base_ledgers, &state.material_ledgers)
            && std::ptr::eq(self.base_compatibility, &state.materials)
    }
    pub(super) fn projection<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<(&Balances, &Balances)>> {
        ctx.charge_work(1, 0)?;
        if let Some(value) = &self.latest {
            if !value.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid("tick projection material pool"));
            }
            Ok(Some((value.materials(), value.world_materials())))
        } else {
            Ok(None)
        }
    }
    pub(in crate::world) fn compatibility(&self) -> &Balances {
        self.latest
            .as_ref()
            .map_or(self.base_compatibility, |v| v.materials())
    }
    pub(in crate::world) fn world<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&Balances>> {
        ctx.charge_work(1, 0)?;
        if let Some(latest) = &self.latest {
            return Ok(Some(latest.world_materials()));
        }
        // The unit World variant's derived Ord comparison does not inspect
        // dynamic ledger suffix strings.
        let height = (usize::BITS - self.base_ledgers.len().max(1).leading_zeros()) as usize;
        ctx.charge_work(
            amount(mul(height, 12)?)?,
            amount(mul(mul(height, 12)?, size_of::<MaterialLedgerId>())?)?,
        )?;
        Ok(self.base_ledgers.get(&MaterialLedgerId::world()))
    }
    /// Prepare after the actual publication's M1/era gate. A returned plan
    /// borrows this exact candidate until apply or drop, so no other material
    /// update can drift between source measurement and installation.
    pub(in crate::world) fn prepare_core_body<'row, C: FnMut() -> bool>(
        &'row mut self,
        event: &DomainEvent,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<PreparedMaterialNormalization<'row, 'a>>> {
        ctx.contribute(move |ctx| {
            ctx.charge_work(1, 0)?;
            // Ordinary publication handles ActionRejected through NoState;
            // the broader replay reducer is not the live consumer oracle.
            if !matches!(
                event,
                DomainEvent::AgentRegistered { .. }
                    | DomainEvent::AgentMoved { .. }
                    | DomainEvent::ActionAccepted { .. }
            ) {
                return Ok(None);
            }
            self.prepare_normalization(maximum, ctx).map(Some)
        })
    }

    /// Original Body reducers prepare normalized materials before looking up
    /// the required target, including a failed Expanded consumption.
    pub(super) fn prepare_body_event<'row, C: FnMut() -> bool>(
        &'row mut self,
        event: &DomainEvent,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedMaterialNormalization<'row, 'a>> {
        ctx.contribute(move |ctx| {
            ctx.charge_work(1, 0)?;
            if !matches!(
                event,
                DomainEvent::BodyAttributesUpdated { .. }
                    | DomainEvent::BodyAttributesRejected { .. }
                    | DomainEvent::BodyInterfaceExpandRejected { .. }
                    | DomainEvent::BodyInterfaceExpanded { .. }
            ) {
                return Err(PagedActionError::Invalid("tick body material domain"));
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

    fn prepare_normalization<'row, C: FnMut() -> bool>(
        &'row mut self,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedMaterialNormalization<'row, 'a>> {
        ctx.contribute(move |ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, size_of::<PreparedMaterialNormalization<'_, '_>>() as u64)?;
            let holder = ctx.memory_budget().reserve(
                size_of::<PreparedMaterialNormalization<'_, '_>>(),
                MemoryClass::Ordinary,
            )?;
            let world = self.world(ctx)?;
            let next =
                ctx.construct_tick_normalized_materials(world, self.compatibility(), maximum)?;
            // The old candidate is another pair of real maps. Its later
            // destruction is independent of the new selected-source clone.
            if let Some(old) = &self.latest {
                pay_old_balances_drop(old.materials(), ctx)?;
                pay_old_balances_drop(old.world_materials(), ctx)?;
            }
            Ok(PreparedMaterialNormalization {
                next,
                target: self,
                _holder: holder,
            })
        })
    }

    /// Convenience for existing private DATA tests. Production publication
    /// separates preparation from the post-capacity, infallible application.
    pub(in crate::world) fn normalize_core_body<C: FnMut() -> bool>(
        &mut self,
        event: &DomainEvent,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool> {
        match self.prepare_core_body(event, maximum, ctx)? {
            Some(plan) => {
                plan.apply();
                Ok(true)
            }
            None => Ok(false),
        }
    }
}

/// The complete new graph precedes its temporary holder reservation. Dropping
/// this plan leaves the borrowed latest candidate unchanged and funded.
pub(in crate::world) struct PreparedMaterialNormalization<'row, 'source> {
    next: OwnedTickNormalizedMaterials,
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
        target.latest = Some(next);
        drop(_holder);
    }
}

/// One owner covers both canonical graphs. Existing native Hot graphs/outer
/// structure have no invented reservation when these Options are None.
#[derive(Default)]
pub(in crate::world) struct MaterialFieldAllocations {
    graphs: Option<MemoryReservation>,
    structure: Option<MemoryReservation>,
}

pub(in crate::world) struct PreparedMaterials {
    compatibility: Balances,
    ledgers: Ledgers,
    old_positions: Vec<usize>,
    world_slot: usize,
    source_count: usize,
    graph_fee: MemoryReservation,
    structure_fee: MemoryReservation,
    _positions_fee: MemoryReservation,
    _holder: MemoryReservation,
}
impl PreparedMaterials {
    pub(in crate::world) fn prepare<C: FnMut() -> bool>(
        mut source: MaterialRows<'_>,
        previous: &MaterialFieldAllocations,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<Self>> {
        ctx.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, 0)?;
            let Some(latest) = source.latest.take() else {
                return Ok(None);
            };
            ctx.charge_work(3, 0)?;
            for fee in [&previous.graphs, &previous.structure]
                .into_iter()
                .flatten()
            {
                if !fee.uses_budget(ctx.memory_budget()) {
                    return Err(PagedActionError::Invalid("tick material canonical pool"));
                }
            }
            ctx.charge_work(1, size_of::<Self>() as u64)?;
            let holder = ctx
                .memory_budget()
                .reserve(size_of::<Self>(), MemoryClass::Ordinary)?;
            let skeleton =
                ctx.construct_tick_material_ledger_skeleton(source.base_ledgers, maximum)?;
            ctx.charge_work(3, 0)?;
            let world_slot = skeleton.world_position();
            let count = skeleton.ledger_count();
            let source_count = source.base_ledgers.len();
            let added = count
                .checked_sub(source_count)
                .filter(|n| *n <= 1)
                .ok_or_else(invalid)?;
            let positions_bytes = mul(source_count, size_of::<usize>())?;
            let positions_fee = ctx
                .memory_budget()
                .reserve(positions_bytes, MemoryClass::Ordinary)?;
            let mut graph_fee = ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?;
            let mut structure_fee = ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?;
            ctx.charge_work(amount(add(source_count, 1)?)?, amount(positions_bytes)?)?;
            let mut old_positions = Vec::with_capacity(source_count);
            if old_positions.capacity() != source_count {
                return Err(invalid());
            }
            // A single typed World key is inserted into an otherwise identical
            // ordered key sequence. Its actual ordinal comes from the WS tree.
            // The old/new mapping needs no post-P key lookup or comparison.
            for old in 0..source_count {
                old_positions.push(add(old, usize::from(added == 1 && old >= world_slot))?);
            }
            let mut compatibility = Balances::new();
            let mut world = Balances::new();
            let mut ledgers = Ledgers::new();
            latest.prepare_into_slots(&mut compatibility, &mut world, &mut graph_fee, ctx)?;
            skeleton.prepare_into_slot(&mut ledgers, &mut structure_fee, ctx)?;
            // World slot exists already. This pre-P typed lookup/move does not
            // insert a node or clone either material graph.
            let height = (usize::BITS - count.max(1).leading_zeros()) as usize;
            ctx.charge_work(
                amount(add(mul(height, 12)?, 1)?)?,
                amount(mul(
                    add(mul(height, 12)?, 1)?,
                    size_of::<MaterialLedgerId>(),
                )?)?,
            )?;
            *ledgers
                .get_mut(&MaterialLedgerId::world())
                .ok_or_else(invalid)? = world;
            // These are the two actual old canonical graphs, not the selected
            // source or the newest candidate. A large stale compatibility map
            // still has real destruction work even when the World source is tiny.
            pay_old_balances_drop(source.base_compatibility, ctx)?;
            let old_height = (usize::BITS - source_count.max(1).leading_zeros()) as usize;
            ctx.charge_work(
                amount(mul(old_height, 12)?)?,
                amount(mul(mul(old_height, 12)?, size_of::<MaterialLedgerId>())?)?,
            )?;
            if let Some(old_world) = source.base_ledgers.get(&MaterialLedgerId::world()) {
                pay_old_balances_drop(old_world, ctx)?;
            }
            // Pre-admit all post-P iterators (including terminals), scalar
            // positions and actual native map-value ownership transfers.
            ctx.charge_work(
                amount(add(mul(add(source_count, count)?, 4)?, 6)?)?,
                amount(add(
                    mul(source_count, size_of::<(MaterialLedgerId, Balances)>())?,
                    mul(2, size_of::<Balances>())?,
                )?)?,
            )?;
            Ok(Some(Self {
                compatibility,
                ledgers,
                old_positions,
                world_slot,
                source_count,
                graph_fee,
                structure_fee,
                _positions_fee: positions_fee,
                _holder: holder,
            }))
        })
    }

    /// P-after: no allocation, search, key comparison, fallible transfer,
    /// budget/context operation or source-value cloning.
    pub(in crate::world) fn install(
        self,
        state: &mut WorldState,
        previous: &mut MaterialFieldAllocations,
    ) {
        // Buffer locals precede their reservations even when an invariant
        // assertion unwinds. This does not make an invalid Ready recoverable.
        let Self {
            graph_fee,
            structure_fee,
            _positions_fee,
            _holder,
            mut ledgers,
            compatibility,
            old_positions,
            world_slot,
            source_count,
        } = self;
        assert_eq!(
            state.material_ledgers.len(),
            source_count,
            "prepared material source keys"
        );
        let old_compatibility = std::mem::replace(&mut state.materials, compatibility);
        let old_ledgers = std::mem::take(&mut state.material_ledgers);
        let mut positions = old_positions.into_iter();
        let mut destinations = ledgers.values_mut().enumerate();
        let mut destination = destinations.next();
        for (_, balance) in old_ledgers {
            let ordinal = positions.next().expect("prepared material ordinal");
            while destination.as_ref().is_some_and(|(i, _)| *i < ordinal) {
                destination = destinations.next();
            }
            let (actual, slot) = destination.take().expect("prepared material destination");
            assert_eq!(actual, ordinal, "prepared material key order");
            if ordinal == world_slot {
                drop(balance);
            } else {
                *slot = balance;
            }
            destination = destinations.next();
        }
        drop(destinations);
        drop(positions);
        // Both old material graphs have now physically died. Other old ledger
        // values were moved intact and their graph ownership was never claimed.
        drop(old_compatibility);
        state.material_ledgers = ledgers;
        drop(previous.graphs.take());
        drop(previous.structure.take());
        previous.graphs = Some(graph_fee);
        previous.structure = Some(structure_fee);
        drop(_positions_fee);
        drop(_holder);
    }
}

#[cfg(test)]
#[path = "paged_tick_materials_tests.rs"]
mod tests;
