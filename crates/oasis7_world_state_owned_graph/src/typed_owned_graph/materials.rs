//! Original compatibility/world material normalization, DATA only.
use super::*;
use oasis7_agent_api::world_action::MaterialLedgerId;
type Balances = BTreeMap<String, i64>;
type Ledgers = BTreeMap<MaterialLedgerId, Balances>;

/// Both independent native graphs precede their one joint reservation.
/// Neither field independently owns or claims that reservation.
pub struct OwnedTickNormalizedMaterials {
    materials: Balances,
    world_materials: Balances,
    fee: MemoryReservation,
}
impl OwnedTickNormalizedMaterials {
    /// Query the real pool; this confers no source or execution qualification.
    pub fn uses_budget(&self, budget: &MemoryBudget) -> bool {
        self.fee.uses_budget(budget)
    }
    pub fn materials(&self) -> &Balances {
        &self.materials
    }
    pub fn world_materials(&self) -> &Balances {
        &self.world_materials
    }

    /// Only pre-publication private empty slots may receive these DATA graphs.
    /// All checks, work and same-pool merging precede either value move.
    pub fn prepare_into_slots<
        'ctx,
        Ctx: crate::control_page_cbor::OwnedGraphControlContext<'ctx>,
    >(
        self,
        materials: &mut Balances,
        world: &mut Balances,
        fee: &mut MemoryReservation,
        ctx: &mut Ctx,
    ) -> Result<()> {
        // Keep the complete value-before-fee owner captured when run
        // rejects before invoking the closure.
        ctx.owned_graph_ctx()
            .run(|ctx| self.prepare_into_slots_inner(materials, world, fee, ctx))
    }
    fn prepare_into_slots_inner<C: FnMut() -> bool>(
        mut self,
        materials: &mut Balances,
        world: &mut Balances,
        fee: &mut MemoryReservation,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        ctx.qualify_owned_control_allocations()?;
        if !materials.is_empty() || !world.is_empty() || fee.bytes() != 0 {
            return Err(ControlPageError::Invalid("material destination slots"));
        }
        if !self.fee.uses_budget(ctx.memory_budget()) || !fee.uses_budget(ctx.memory_budget()) {
            return Err(ControlPageError::Invalid(
                "material reservation pools differ",
            ));
        }
        ctx.charge_work(2, mul(2, size_of::<Balances>())? as u64)?;
        fee.merge(&mut self.fee)
            .map_err(ControlPageError::Invalid)?;
        *materials = self.materials;
        *world = self.world_materials;
        Ok(())
    }
}

/// Only keys and fresh empty value slots are allocated. Existing ledger
/// graphs remain in the source World until its final prepared installation.
pub struct OwnedTickMaterialLedgerSkeleton {
    value: Ledgers,
    world_position: usize,
    fee: MemoryReservation,
}
impl OwnedTickMaterialLedgerSkeleton {
    pub fn world_position(&self) -> usize {
        self.world_position
    }
    pub fn ledger_count(&self) -> usize {
        self.value.len()
    }
    pub fn prepare_into_slot<
        'ctx,
        Ctx: crate::control_page_cbor::OwnedGraphControlContext<'ctx>,
    >(
        self,
        slot: &mut Ledgers,
        fee: &mut MemoryReservation,
        ctx: &mut Ctx,
    ) -> Result<()> {
        // Keep the complete value-before-fee owner captured when run
        // rejects before invoking the closure.
        ctx.owned_graph_ctx()
            .run(|ctx| self.prepare_into_slot_inner(slot, fee, ctx))
    }
    fn prepare_into_slot_inner<C: FnMut() -> bool>(
        mut self,
        slot: &mut Ledgers,
        fee: &mut MemoryReservation,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        ctx.qualify_owned_control_allocations()?;
        if !slot.is_empty() || fee.bytes() != 0 {
            return Err(ControlPageError::Invalid(
                "material ledger destination slot",
            ));
        }
        if !self.fee.uses_budget(ctx.memory_budget()) || !fee.uses_budget(ctx.memory_budget()) {
            return Err(ControlPageError::Invalid(
                "material ledger reservation pools differ",
            ));
        }
        ctx.charge_work(1, size_of::<Ledgers>() as u64)?;
        fee.merge(&mut self.fee)
            .map_err(ControlPageError::Invalid)?;
        *slot = self.value;
        Ok(())
    }
}

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    pub fn construct_tick_normalized_materials(
        &mut self,
        latest_world: Option<&Balances>,
        latest_compatibility: &Balances,
        maximum: usize,
    ) -> Result<OwnedTickNormalizedMaterials> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, 0)?;
            let source = crate::state::core_policy_transition::normalized_material_source(
                latest_world,
                latest_compatibility,
            );
            // These are two real destination maps, so each clone gets its own
            // physical graph traversal/work and allocation admission.
            let mut bytes = mul(2, size_of::<Balances>())?;
            for _ in 0..2 {
                bytes = add(
                    bytes,
                    children::<false, _, _>(
                        source,
                        &mut Work {
                            ctx,
                            fresh_empty_trees: false,
                        },
                        0,
                    )?,
                )?;
            }
            let fee = reserve(ctx, bytes, maximum)?;
            let materials = source.clone();
            let world_materials = source.clone();
            Ok(OwnedTickNormalizedMaterials {
                materials,
                world_materials,
                fee,
            })
        })
    }

    pub fn construct_tick_material_ledger_skeleton(
        &mut self,
        source: &Ledgers,
        maximum: usize,
    ) -> Result<OwnedTickMaterialLedgerSkeleton> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let maximum_count = add(source.len(), 1)?;
            let height = (usize::BITS - maximum_count.max(1).leading_zeros()) as usize;
            // Looking up the unit World variant does not inspect a String.
            ctx.charge_work(
                mul(height, 12)? as u64,
                mul(mul(height, 12)?, size_of::<MaterialLedgerId>())? as u64,
            )?;
            let added = usize::from(!source.contains_key(&MaterialLedgerId::world()));
            let count = add(source.len(), added)?;
            ctx.charge_work(add(source.len(), 1)? as u64, 0)?;
            let mut key_bytes = 0;
            let mut longest = size_of::<MaterialLedgerId>();
            for key in source.keys() {
                let bytes = children::<false, _, _>(
                    key,
                    &mut Work {
                        ctx,
                        fresh_empty_trees: false,
                    },
                    1,
                )?;
                key_bytes = add(key_bytes, bytes)?;
                longest = longest.max(add(bytes, size_of::<MaterialLedgerId>())?);
            }
            let comparisons = mul(mul(height, 12)?, maximum_count)?;
            ctx.charge_work(
                comparisons as u64,
                mul(comparisons, mul(longest, 2)?)? as u64,
            )?;
            let nodes = oasis7_proto::memory_budget::requested_btree_bytes::<
                MaterialLedgerId,
                Balances,
            >(count)
            .ok_or_else(overflow)?;
            let bytes = add(size_of::<Ledgers>(), add(nodes, key_bytes)?)?;
            let fee = reserve(ctx, bytes, maximum)?;
            ctx.charge_work(
                add(mul(count, 2)?, 2)? as u64,
                add(key_bytes, nodes)? as u64,
            )?;
            let mut value = Ledgers::new();
            for key in source.keys() {
                value.insert(key.clone(), Balances::new());
            }
            value.entry(MaterialLedgerId::world()).or_default();
            // Derive the World slot from the actual typed Ord, not a second
            // enum ordering table. This index is used before P to plan moves.
            let world_position = value
                .keys()
                .position(|key| matches!(key, MaterialLedgerId::World))
                .ok_or(ControlPageError::Invalid("material world slot"))?;
            Ok(OwnedTickMaterialLedgerSkeleton {
                value,
                world_position,
                fee,
            })
        })
    }
}

#[cfg(test)]
#[path = "materials_tests.rs"]
mod tests;
