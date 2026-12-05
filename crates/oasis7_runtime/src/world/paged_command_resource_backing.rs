//! Stable-key resource fee migration shared by actual runtime and lifecycle writers.
use super::*;

pub(super) fn lookup<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    count: usize,
    key: &str,
) -> Result<(), PagedActionError> {
    let height = usize::BITS as usize - count.max(1).leading_zeros() as usize;
    let comparisons = mul(add(height, 2)?, 12)?;
    ctx.charge_work(
        comparisons as u64,
        mul(mul(comparisons, key.len())?, 2)? as u64,
    )?;
    Ok(())
}
pub(super) fn iteration<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    count: usize,
) -> Result<(), PagedActionError> {
    let height = usize::BITS as usize - count.max(1).leading_zeros() as usize;
    ctx.charge_work(add(add(mul(count, 2)?, mul(height, 2)?)?, 1)? as u64, 0)?;
    Ok(())
}
pub(super) fn tree<K, V>(n: usize) -> Result<usize, PagedActionError> {
    requested_btree_bytes::<K, V>(n).ok_or(PagedActionError::Invalid("replayed resource tree"))
}

/// Owns the already-paid key skeleton. It does not validate amounts or write World.
pub(super) struct ReadyResourceSlots<'p> {
    payer: &'p str,
    slots: BTreeMap<String, Option<MemoryReservation>>,
    fee: MemoryReservation,
}
/// Keep these former graph funders through the original mutation. The new
/// ledger funders cover the resulting graph, including unwind/error cleanup.
pub(super) struct PreviousResourceBacking {
    _stock: Option<MemoryReservation>,
    _treasury: Option<MemoryReservation>,
}
impl<'p> ReadyResourceSlots<'p> {
    pub(super) fn prepare<C: FnMut() -> bool>(
        world: &World,
        previous: &CommandFieldAllocations,
        payer: &'p str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, PagedActionError> {
        for fee in previous.resources.iter().chain(previous.agent_slots.iter()) {
            if !fee.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid("replayed resource ledger pool"));
            }
        }
        iteration(ctx, previous.agent_values.len())?;
        let mut keys = 0;
        let mut bytes = 0;
        for (id, fee) in &previous.agent_values {
            if let Some(fee) = fee
                && !fee.uses_budget(ctx.memory_budget())
            {
                return Err(PagedActionError::Invalid("replayed stock ledger pool"));
            }
            lookup(ctx, world.state.agents.len(), id)?;
            if world.state.agents.contains_key(id) {
                keys = add(keys, 1)?;
                bytes = add(bytes, id.len())?;
            }
        }
        lookup(ctx, previous.agent_values.len(), payer)?;
        let existing = previous.agent_values.contains_key(payer);
        if !existing {
            keys = add(keys, 1)?;
            bytes = add(bytes, payer.len())?;
        }
        let slots_fee = ctx.memory_budget().reserve(
            add(tree::<String, Option<MemoryReservation>>(keys)?, bytes)?,
            MemoryClass::Ordinary,
        )?;
        let mut slots = BTreeMap::new();
        iteration(ctx, previous.agent_values.len())?;
        for id in previous.agent_values.keys() {
            lookup(ctx, world.state.agents.len(), id)?;
            if world.state.agents.contains_key(id) {
                lookup(ctx, keys, id)?;
                ctx.charge_work(1, id.len() as u64)?;
                slots.insert(id.clone(), None);
            }
        }
        if !existing {
            lookup(ctx, keys, payer)?;
            ctx.charge_work(1, payer.len() as u64)?;
            slots.insert(payer.to_owned(), None);
        }
        // Admit all remaining lookups before changing the sole candidate.
        iteration(ctx, previous.agent_values.len())?;
        for id in previous.agent_values.keys() {
            lookup(ctx, keys, id)?;
        }
        lookup(ctx, world.state.agents.len(), payer)?;
        lookup(ctx, keys, payer)?;
        ctx.charge_work(8, 0)?;

        Ok(Self {
            payer,
            slots,
            fee: slots_fee,
        })
    }
    /// All destination slots and comparisons have been admitted by prepare.
    /// A None treasury leaves the original graph and its fee untouched.
    pub(super) fn install(
        mut self,
        previous: &mut CommandFieldAllocations,
        stock_fee: MemoryReservation,
        treasury_fee: Option<MemoryReservation>,
    ) -> PreviousResourceBacking {
        for (id, fee) in std::mem::take(&mut previous.agent_values) {
            if let Some(slot) = self.slots.get_mut(&id) {
                *slot = fee;
            } else {
                // The corresponding cell has already been removed from World.
                drop(fee);
            }
        }
        let stock = self
            .slots
            .get_mut(self.payer)
            .expect("prepared stock slot")
            .replace(stock_fee);
        let treasury = treasury_fee.and_then(|fee| previous.resources.replace(fee));
        previous.agent_values = self.slots;
        // The old map's keys/nodes died above, before their backing fee.
        previous.agent_slots = Some(self.fee);
        PreviousResourceBacking {
            _stock: stock,
            _treasury: treasury,
        }
    }
}
