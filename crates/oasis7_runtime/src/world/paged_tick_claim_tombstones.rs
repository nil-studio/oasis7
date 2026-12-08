//! Paid deletion at the exact outer claim key, with acquisition sequences retained.

use super::{
    Admitted, AgentClaimState, CAPACITY, ClaimRows, ControlPageContext, MapGrowth, MemoryClass,
    MemoryReservation, PagedActionError, Result, Update, pay_lookup,
};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct ClaimTombstones {
    rows: BTreeMap<String, Update<()>>,
    nodes: Option<MemoryReservation>,
}

impl ClaimTombstones {
    pub(super) fn len(&self) -> usize {
        self.rows.len()
    }

    pub(super) fn accepted<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&str>> {
        if self.rows.is_empty() {
            return Ok(None);
        }
        pay_lookup(self.rows.len(), key, ctx)?;
        let Some((key, row)) = self.rows.get_key_value(key) else {
            return Ok(None);
        };
        Self::qualify(row, ctx)?;
        Ok(Some(key))
    }

    fn qualify<C: FnMut() -> bool>(
        row: &Update<()>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        ctx.charge_work(1, 0)?;
        if !row.fee.uses_budget(ctx.memory_budget())
            || !row._key_fee.uses_budget(ctx.memory_budget())
        {
            return Err(PagedActionError::Invalid(CAPACITY));
        }
        Ok(())
    }

    pub(super) fn append<'row, C: FnMut() -> bool>(
        &'row self,
        stages: &mut Vec<(&'row str, Option<&'row AgentClaimState>)>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        for (key, row) in &self.rows {
            Self::qualify(row, ctx)?;
            stages.push((key, None));
        }
        Ok(())
    }

    pub(super) fn revive(&mut self, key: &str) {
        self.rows.remove(key);
    }
}

pub(in crate::world::paged_tick) struct PreparedClaimDeletion {
    row: Update<()>,
    growth: MapGrowth,
    epoch: u64,
}

impl PreparedClaimDeletion {
    pub(in crate::world::paged_tick) fn apply(self, claims: &mut ClaimRows<'_>) {
        let Self {
            mut row,
            growth,
            epoch,
        } = self;
        claims.rows.remove(&row.key);
        growth.apply(&mut claims.tombstones.nodes);
        claims
            .tombstones
            .rows
            .insert(std::mem::take(&mut row.key), row);
        claims.last_epoch = Some(epoch);
    }
}

impl ClaimRows<'_> {
    pub(in crate::world::paged_tick) fn prepare_terminal_delete<C: FnMut() -> bool>(
        &self,
        key: &str,
        terminal_epoch: u64,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedClaimDeletion> {
        self.qualify(ctx)?;
        if key.len() > maximum {
            return Err(PagedActionError::Invalid(CAPACITY));
        }
        let current = self.tombstones.accepted(key, ctx)?;
        let count = self
            .tombstones
            .len()
            .checked_add(usize::from(current.is_none()))
            .ok_or(PagedActionError::Invalid(CAPACITY))?;
        pay_lookup(count, key, ctx)?;
        // The infallible deletion also looks up the same key in the update bank.
        pay_lookup(self.rows.len(), key, ctx)?;
        let growth = MapGrowth::prepare::<String, Update<()>, _>(
            count,
            self.tombstones.nodes.as_ref(),
            ctx,
        )?;
        let fee = ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?;
        let row = Update::new(key, Admitted::new((), fee), ctx)?;
        let epoch = self.last_epoch(ctx)?.max(terminal_epoch);
        Ok(PreparedClaimDeletion { row, growth, epoch })
    }
}
