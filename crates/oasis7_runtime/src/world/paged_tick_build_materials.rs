//! Funded ledger replacements for a detached factory start.
use super::super::build_factory::MapGrowth;
use super::*;
use crate::world::paged_actions::PagedActionError;
use oasis7_proto::memory_budget::{ReservedValue, requested_btree_bytes};

#[derive(Default)]
pub(super) struct BuildMaterials {
    ledgers: BTreeMap<MaterialLedgerId, BuildLedger>,
    nodes: Option<MemoryReservation>,
}

struct BuildLedger {
    balances: ReservedValue<Balances>,
    _key_fee: MemoryReservation,
}

impl BuildMaterials {
    pub(super) fn lookup<C: FnMut() -> bool>(
        &self,
        id: &MaterialLedgerId,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&Balances>> {
        // An empty overlay performs no tree lookup on the original ledger path.
        if self.ledgers.is_empty() {
            return Ok(None);
        }
        pay_ledger_lookup(self.ledgers.len(), id, ctx)?;
        let ledger = self.ledgers.get(id);
        if ledger.is_some_and(|row| {
            !row._key_fee.uses_budget(ctx.memory_budget())
                || !row.balances.uses_budget(ctx.memory_budget())
        }) {
            return Err(PagedActionError::Invalid("tick build ledger pool"));
        }
        Ok(ledger.map(|row| &*row.balances))
    }
}

fn key_bytes(id: &MaterialLedgerId) -> usize {
    match id {
        MaterialLedgerId::World => 0,
        MaterialLedgerId::Agent(id)
        | MaterialLedgerId::Site(id)
        | MaterialLedgerId::Factory(id) => id.len(),
    }
}

pub(super) fn pay_ledger_lookup<C: FnMut() -> bool>(
    count: usize,
    id: &MaterialLedgerId,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    let height = (usize::BITS - count.max(1).leading_zeros()) as usize;
    let probes = mul(height, 12)?;
    let bytes = add(size_of::<MaterialLedgerId>(), mul(key_bytes(id), 2)?)?;
    ctx.charge_work(amount(probes)?, amount(mul(probes, bytes)?)?)?;
    Ok(())
}

pub(in super::super) struct PreparedBuildMaterials {
    selected: (MaterialLedgerId, BuildLedger),
    world: Option<BuildLedger>,
    growth: MapGrowth,
}

impl PreparedBuildMaterials {
    pub(in super::super) fn apply(self, rows: &mut MaterialRows<'_>) {
        let Self {
            selected: (id, ledger),
            world,
            growth,
        } = self;
        growth.apply(&mut rows.build.nodes);
        if let Some(world) = world {
            rows.build.ledgers.insert(MaterialLedgerId::World, world);
        }
        // std BTreeMap preserves the old key, so discard the old key and its fee together.
        drop(rows.build.ledgers.remove_entry(&id));
        rows.build.ledgers.insert(id, ledger);
    }
}

impl MaterialRows<'_> {
    pub(in super::super) fn build_balance<C: FnMut() -> bool>(
        &self,
        id: &MaterialLedgerId,
        kind: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<i64> {
        let balances = self.build_source(id, ctx)?;
        super::super::agents::pay_lookup(balances.map_or(0, Balances::len), kind, ctx)?;
        Ok(balances
            .and_then(|balances| balances.get(kind))
            .copied()
            .unwrap_or(0))
    }

    pub(in super::super) fn raw_balance<C: FnMut() -> bool>(
        &self,
        id: &MaterialLedgerId,
        kind: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<i64> {
        let balances = self.ledger(id, ctx)?;
        super::super::agents::pay_lookup(balances.map_or(0, Balances::len), kind, ctx)?;
        Ok(balances
            .and_then(|balances| balances.get(kind))
            .copied()
            .unwrap_or(0))
    }

    fn build_source<C: FnMut() -> bool>(
        &self,
        id: &MaterialLedgerId,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&Balances>> {
        let ledger = self.ledger(id, ctx)?;
        if *id == MaterialLedgerId::World && ledger.is_none_or(Balances::is_empty) {
            return self.compatibility(ctx).map(Some);
        }
        Ok(ledger)
    }

    pub(in super::super) fn prepare_ledger_writes<
        'kind,
        C: FnMut() -> bool,
        I: Iterator<Item = (&'kind str, i64)>,
    >(
        &self,
        id: &MaterialLedgerId,
        updates: impl Fn() -> I,
        allow_new_keys: bool,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedBuildMaterials> {
        self.qualify(ctx)?;
        let selected = self.prepare_build_ledger(id, updates, allow_new_keys, maximum, ctx)?;
        // Every build normalizes World compatibility even for a non-World debit.
        let world_id = MaterialLedgerId::World;
        let world = if *id != world_id && self.build.lookup(&world_id, ctx)?.is_none() {
            Some(
                self.prepare_build_ledger(&world_id, std::iter::empty, false, maximum, ctx)?
                    .1,
            )
        } else {
            None
        };
        pay_ledger_lookup(self.build.ledgers.len(), id, ctx)?;
        let count = add(
            self.build.ledgers.len(),
            usize::from(!self.build.ledgers.contains_key(id)) + usize::from(world.is_some()),
        )?;
        pay_ledger_lookup(count, id, ctx)?;
        pay_ledger_lookup(count, id, ctx)?;
        if world.is_some() {
            pay_ledger_lookup(count, &world_id, ctx)?;
        }
        let growth = MapGrowth::prepare::<MaterialLedgerId, BuildLedger, _>(
            count,
            self.build.nodes.as_ref(),
            ctx,
        )?;
        Ok(PreparedBuildMaterials {
            selected,
            world,
            growth,
        })
    }

    fn prepare_build_ledger<'kind, C: FnMut() -> bool, I: Iterator<Item = (&'kind str, i64)>>(
        &self,
        id: &MaterialLedgerId,
        updates: impl Fn() -> I,
        allow_new_keys: bool,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(MaterialLedgerId, BuildLedger)> {
        let base = self.build_source(id, ctx)?;
        let count = base.map_or(0, Balances::len);
        let mut bytes = size_of::<Balances>();
        if let Some(base) = base {
            for kind in base.keys() {
                ctx.charge_work(1, amount(kind.len())?)?;
                bytes = add(bytes, kind.len())?;
                super::super::agents::pay_lookup(count, kind, ctx)?;
            }
        }
        // Recycle may introduce keys. Build and Maintain only debit known keys.
        let mut inserts = 0usize;
        if allow_new_keys {
            for (kind, amount) in updates() {
                super::super::agents::pay_lookup(count, kind, ctx)?;
                if amount != 0 && !base.is_some_and(|balances| balances.contains_key(kind)) {
                    inserts = add(inserts, 1)?;
                    bytes = add(bytes, kind.len())?;
                }
            }
        }
        let count = add(count, inserts)?;
        for (kind, _) in updates() {
            super::super::agents::pay_lookup(count, kind, ctx)?;
            if inserts > 0 {
                super::super::agents::pay_lookup(count, kind, ctx)?;
            }
        }
        bytes = add(
            bytes,
            requested_btree_bytes::<String, i64>(count.max(1)).ok_or_else(invalid)?,
        )?;
        if bytes > maximum {
            return Err(PagedActionError::Invalid("tick build material maximum"));
        }
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let mut balances = base.cloned().unwrap_or_default();
        for (kind, amount) in updates() {
            if amount == 0 {
                balances.remove(kind);
            } else {
                if let Some(existing) = balances.get_mut(kind) {
                    *existing = amount;
                } else if allow_new_keys {
                    balances.insert(kind.to_owned(), amount);
                } else {
                    return Err(invalid());
                }
            }
        }
        if let Some(old) = self.build.lookup(id, ctx)? {
            pay_old_balances_drop(old, ctx)?;
        }
        let key = key_bytes(id);
        ctx.charge_work(1, amount(key)?)?;
        let key_fee = ctx.memory_budget().reserve(key, MemoryClass::Ordinary)?;
        Ok((
            id.clone(),
            BuildLedger {
                balances: fee.retain(balances),
                _key_fee: key_fee,
            },
        ))
    }
}
