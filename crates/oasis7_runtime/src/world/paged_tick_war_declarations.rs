//! Funded native war declarations retained by one private Tick.
use super::super::{Admitted, Update};
use super::{agents::pay_lookup, build_factory::MapGrowth};
use crate::{WarState, WorldState, world::paged_actions::PagedActionError};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_world_state::{
    control_page_cbor::ControlPageContext, world::alliance_war_publication::WarDeclarationFields,
};
use std::{collections::BTreeMap, mem::size_of};

type Result<T> = std::result::Result<T, PagedActionError>;

#[derive(Default)]
pub(super) struct WarDeclarations {
    rows: BTreeMap<String, Update<WarState>>,
    nodes: Option<MemoryReservation>,
}

fn invalid() -> PagedActionError {
    PagedActionError::Invalid("ordinary war declaration state row")
}

pub(super) struct Projection<'a> {
    pub(super) rows: Vec<(&'a str, &'a WarState)>,
    _fee: MemoryReservation,
}
impl WarDeclarations {
    pub(super) fn get<'a, C: FnMut() -> bool>(
        &'a self,
        base: &'a WorldState,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&'a WarState>> {
        pay_lookup(self.rows.len(), key, ctx)?;
        if let Some(row) = self.rows.get(key) {
            return self.checked(row, ctx).map(Some);
        }
        pay_lookup(base.wars.len(), key, ctx)?;
        Ok(base.wars.get(key))
    }

    fn checked<'a, C: FnMut() -> bool>(
        &self,
        row: &'a Update<WarState>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<&'a WarState> {
        if !row.fee.uses_budget(ctx.memory_budget())
            || !row._key_fee.uses_budget(ctx.memory_budget())
            || self
                .nodes
                .as_ref()
                .is_some_and(|fee| !fee.uses_budget(ctx.memory_budget()))
        {
            return Err(invalid());
        }
        Ok(&row.value)
    }

    pub(super) fn visit<'a, C: FnMut() -> bool>(
        &'a self,
        base: &'a WorldState,
        ctx: &mut ControlPageContext<'_, C>,
        mut visit: impl FnMut(&'a str, &'a WarState, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<bool> {
        for (key, row) in &base.wars {
            ctx.charge_work(1, 0)?;
            if visit(key, row, ctx)? {
                return Ok(true);
            }
        }
        for (key, row) in &self.rows {
            ctx.charge_work(1, 0)?;
            if visit(key, self.checked(row, ctx)?, ctx)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn active_conflict<C: FnMut() -> bool>(
        &self,
        base: &WorldState,
        settled: &super::gameplay_war_publication::WarRows,
        alliances: &[&str],
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool> {
        self.visit(base, ctx, |key, war, ctx| {
            ctx.charge_work(1, 0)?;
            if !war.active || settled.is_settled(key, ctx)? {
                return Ok(false);
            }
            for side in [&war.aggressor_alliance_id, &war.defender_alliance_id] {
                for candidate in alliances.iter().copied() {
                    ctx.charge_work(1, side.len().min(candidate.len()) as u64)?;
                    if side == candidate {
                        return Ok(true);
                    }
                }
            }
            Ok(false)
        })
    }

    pub(super) fn project<C: FnMut() -> bool>(
        &self,
        base: &WorldState,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<Projection<'_>>> {
        if self.rows.is_empty() {
            return Ok(None);
        }
        let bytes = self
            .rows
            .len()
            .checked_mul(size_of::<(&str, &WarState)>())
            .ok_or_else(invalid)?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        // Pay for both canonical passes, including the declaration-only path.
        for key in base.wars.keys() {
            ctx.charge_work(8, 8_u64.saturating_mul(key.len() as u64))?;
        }
        let mut rows = Vec::with_capacity(self.rows.len());
        for (key, row) in &self.rows {
            ctx.charge_work(12, 12_u64.saturating_mul(key.len() as u64))?;
            pay_lookup(base.wars.len(), key, ctx)?;
            if base.wars.contains_key(key) {
                return Err(invalid());
            }
            rows.push((key.as_str(), self.checked(row, ctx)?));
        }
        Ok(Some(Projection { rows, _fee: fee }))
    }

    pub(super) fn prepare<C: FnMut() -> bool>(
        &self,
        base: &WorldState,
        declaration: &WarDeclarationFields<'_>,
        now: u64,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedDeclaration> {
        ctx.qualify_owned_control_allocations()?;
        let key = declaration.war_id;
        if self.get(base, key, ctx)?.is_some() {
            return Err(invalid());
        }
        let mut bytes = 0_usize;
        for field in declaration.text() {
            ctx.charge_work(1, field.len() as u64)?;
            bytes = bytes.checked_add(field.len()).ok_or_else(invalid)?;
        }
        if bytes
            .checked_add(key.len())
            .and_then(|bytes| bytes.checked_add(size_of::<WarState>()))
            .is_none_or(|bytes| bytes > maximum)
        {
            return Err(invalid());
        }
        let count = self.rows.len().checked_add(1).ok_or_else(invalid)?;
        pay_lookup(count, key, ctx)?;
        let growth =
            MapGrowth::prepare::<String, Update<WarState>, _>(count, self.nodes.as_ref(), ctx)?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let row = Update::new(key, Admitted::new(declaration.own(now), fee), ctx)?;
        Ok(PreparedDeclaration { row, growth })
    }
}

pub(super) struct PreparedDeclaration {
    row: Update<WarState>,
    growth: MapGrowth,
}

impl PreparedDeclaration {
    pub(super) fn apply(mut self, rows: &mut WarDeclarations) {
        self.growth.apply(&mut rows.nodes);
        rows.rows
            .insert(std::mem::take(&mut self.row.key), self.row);
    }
}
