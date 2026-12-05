//! Original runtime debits without copying the payer's complete AgentCell.
use super::*;
use crate::ModuleRuntimeChargeEvent;
use crate::world::capability_authorization_command_stage::IndexedCommandControl;
use crate::world::effect_event_stage::StageError;
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};

#[cfg(test)]
#[path = "paged_command_replay_resources_tests.rs"]
mod tests;

// The fixed resource-tree work bounds below cover this complete enum.
const _: fn(ResourceKind) = |kind| match kind {
    ResourceKind::Data | ResourceKind::Electricity => (),
};

fn lookup<C: FnMut() -> bool>(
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
fn iteration<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    count: usize,
) -> Result<(), PagedActionError> {
    let height = usize::BITS as usize - count.max(1).leading_zeros() as usize;
    ctx.charge_work(add(add(count, height)?, 1)? as u64, 0)?;
    Ok(())
}
fn tree<K, V>(n: usize) -> Result<usize, PagedActionError> {
    requested_btree_bytes::<K, V>(n).ok_or(PagedActionError::Invalid("replayed resource tree"))
}
fn paid_error(error: crate::WorldError, fee: MemoryReservation) -> PagedActionError {
    StageError::PaidWorld { error, _fee: fee }.into()
}

impl CommandFieldAllocations {
    pub(in crate::world) fn apply_replayed_charge<
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    >(
        &mut self,
        world: &mut World,
        now: u64,
        charge: &ModuleRuntimeChargeEvent,
        control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    ) -> Result<(), PagedActionError> {
        control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| ctx.contribute(|ctx| self.apply_charge(world, now, charge, ctx)))
        })
    }

    fn apply_charge<C: FnMut() -> bool>(
        &mut self,
        world: &mut World,
        now: u64,
        charge: &ModuleRuntimeChargeEvent,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        ctx.qualify_owned_control_allocations()?;
        // The shared kernel's only variable diagnostic operand is the payer.
        // Two i64s, the fixed StockError enum and both ResourceKind spellings
        // fit 256 bytes. Qualified String growth, including old/new overlap,
        // is bounded by 4*final+8, independent of the payer's length.
        let diagnostic = add(charge.payer_agent_id.len(), 256)?;
        ctx.charge_work(128, mul(diagnostic, 8)? as u64)?;
        let error_fee = ctx
            .memory_budget()
            .reserve(add(mul(diagnostic, 4)?, 8)?, MemoryClass::Ordinary)?;
        if let Err(error) = crate::world::incremental_module_fee::validate_amounts(charge) {
            return Err(paid_error(error, error_fee));
        }
        lookup(ctx, world.state.agents.len(), &charge.payer_agent_id)?;
        let Some(cell) = world.state.agents.get(&charge.payer_agent_id) else {
            return Err(paid_error(
                crate::WorldError::AgentNotFound {
                    agent_id: charge.payer_agent_id.clone(),
                },
                error_fee,
            ));
        };
        // ResourceKind is the original closed two-variant enum. The kernel
        // can remove entries but never grow the payer stock beyond its base.
        ctx.charge_work(128, 0)?;
        let stock_fee = ctx.memory_budget().reserve(
            tree::<ResourceKind, i64>(cell.state.resources.amounts.len())?,
            MemoryClass::Ordinary,
        )?;
        let mut stock = cell.state.resources.clone();
        let mut positive = 0;
        if charge.compute_fee_amount > 0 {
            positive += 1;
        }
        if charge.electricity_fee_amount > 0
            && (positive == 0 || charge.electricity_fee_kind != charge.compute_fee_kind)
        {
            positive += 1;
        }
        let updates_fee = ctx
            .memory_budget()
            .reserve(tree::<ResourceKind, i64>(positive)?, MemoryClass::Ordinary)?;
        let updates = match crate::world::incremental_module_fee::prepare_balances(
            charge,
            &mut stock,
            |kind| world.state.resources.get(&kind).copied(),
        ) {
            Ok(updates) => updates,
            Err(error) => return Err(paid_error(error, error_fee)),
        };
        let treasury_count = add(
            world.state.resources.len(),
            updates
                .keys()
                .filter(|kind| !world.state.resources.contains_key(kind))
                .count(),
        )?;
        let treasury_fee = ctx.memory_budget().reserve(
            tree::<ResourceKind, i64>(treasury_count)?,
            MemoryClass::Ordinary,
        )?;
        let mut treasury = world.state.resources.clone();
        treasury.extend(updates);
        drop(updates_fee);

        for fee in self.resources.iter().chain(self.agent_slots.iter()) {
            if !fee.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid("replayed resource ledger pool"));
            }
        }
        iteration(ctx, self.agent_values.len())?;
        let mut keys = 0;
        let mut bytes = 0;
        for (id, fee) in &self.agent_values {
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
        lookup(ctx, self.agent_values.len(), &charge.payer_agent_id)?;
        let existing = self.agent_values.contains_key(&charge.payer_agent_id);
        if !existing {
            keys = add(keys, 1)?;
            bytes = add(bytes, charge.payer_agent_id.len())?;
        }
        let slots_fee = ctx.memory_budget().reserve(
            add(tree::<String, Option<MemoryReservation>>(keys)?, bytes)?,
            MemoryClass::Ordinary,
        )?;
        let mut slots = BTreeMap::new();
        iteration(ctx, self.agent_values.len())?;
        for id in self.agent_values.keys() {
            lookup(ctx, world.state.agents.len(), id)?;
            if world.state.agents.contains_key(id) {
                lookup(ctx, keys, id)?;
                ctx.charge_work(1, id.len() as u64)?;
                slots.insert(id.clone(), None);
            }
        }
        if !existing {
            lookup(ctx, keys, &charge.payer_agent_id)?;
            ctx.charge_work(1, charge.payer_agent_id.len() as u64)?;
            slots.insert(charge.payer_agent_id.clone(), None);
        }
        // Admit all remaining lookups before changing the sole candidate.
        iteration(ctx, self.agent_values.len())?;
        for id in self.agent_values.keys() {
            lookup(ctx, keys, id)?;
        }
        lookup(ctx, world.state.agents.len(), &charge.payer_agent_id)?;
        lookup(ctx, keys, &charge.payer_agent_id)?;
        ctx.charge_work(8, 0)?;

        let cell = world
            .state
            .agents
            .get_mut(&charge.payer_agent_id)
            .expect("prepared payer");
        cell.state.resources = stock;
        cell.last_active = now;
        world.state.resources = treasury;
        self.resources = Some(treasury_fee);
        for (id, fee) in std::mem::take(&mut self.agent_values) {
            if let Some(slot) = slots.get_mut(&id) {
                *slot = fee;
            } else {
                // This payer was already removed from the actual World.
                drop(fee);
            }
        }
        *slots
            .get_mut(&charge.payer_agent_id)
            .expect("prepared stock slot") = Some(stock_fee);
        self.agent_values = slots;
        self.agent_slots = Some(slots_fee);
        drop(error_fee);
        Ok(())
    }
}
