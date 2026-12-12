//! Paid latest nonce rows from accepted authenticated collection.
use super::super::super::{Admitted, Update};
use super::super::{
    agents::pay_lookup,
    build_factory::MapGrowth,
    claims::root::{Edit, pay_projection},
};
use crate::{WorldState, world::paged_actions::PagedActionError};
use oasis7_proto::memory_budget::{
    MemoryBudget, MemoryClass, MemoryReservation, ReservedValue, requested_btree_bytes,
};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use std::collections::BTreeMap;

type Result<T> = std::result::Result<T, PagedActionError>;
type ByKey = BTreeMap<String, u64>;
type NonceProjection<'a> = ReservedValue<Vec<Edit<'a, ByKey>>>;

fn invalid() -> PagedActionError {
    PagedActionError::Invalid("authenticated collection nonce source or extent")
}

pub(in crate::world) struct NonceRows<'a> {
    base: &'a WorldState,
    memory: MemoryBudget,
    rows: BTreeMap<String, Update<ByKey>>,
    nodes: Option<MemoryReservation>,
}

pub(super) struct PreparedNonce {
    row: Update<ByKey>,
    nodes: MapGrowth,
}

impl PreparedNonce {
    pub(super) fn install(self, rows: &mut NonceRows<'_>) {
        let Self { mut row, nodes } = self;
        nodes.apply(&mut rows.nodes);
        let key = std::mem::take(&mut row.key);
        rows.rows.insert(key, row);
    }
}

impl<'a> NonceRows<'a> {
    pub(in crate::world) fn new(base: &'a WorldState, memory: &MemoryBudget) -> Self {
        Self {
            base,
            memory: memory.clone(),
            rows: BTreeMap::new(),
            nodes: None,
        }
    }

    fn by_player<C: FnMut() -> bool>(
        &self,
        player: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&ByKey>> {
        ctx.charge_work(2, 0)?;
        if !self.memory.same_pool(ctx.memory_budget())
            || self
                .nodes
                .as_ref()
                .is_some_and(|fee| !fee.uses_budget(ctx.memory_budget()))
        {
            return Err(invalid());
        }
        pay_lookup(self.rows.len(), player, ctx)?;
        if let Some(row) = self.rows.get(player) {
            if !row.fee.uses_budget(ctx.memory_budget())
                || !row._key_fee.uses_budget(ctx.memory_budget())
            {
                return Err(invalid());
            }
            return Ok(Some(&row.value));
        }
        let base = &self.base.authenticated_collect_data_last_nonces;
        pay_lookup(base.len(), player, ctx)?;
        Ok(base.get(player))
    }

    pub(super) fn last<C: FnMut() -> bool>(
        &self,
        player: &str,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<u64> {
        let Some(row) = self.by_player(player, ctx)? else {
            return Ok(0);
        };
        pay_lookup(row.len(), key, ctx)?;
        Ok(row.get(key).copied().unwrap_or(0))
    }

    pub(super) fn prepare<C: FnMut() -> bool>(
        &self,
        player: &str,
        key: &str,
        nonce: u64,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedNonce> {
        ctx.qualify_owned_control_allocations()?;
        let previous = self.by_player(player, ctx)?;
        let capacity = previous.map_or(0, BTreeMap::len);
        pay_lookup(capacity, key, ctx)?;
        let existing = previous.and_then(|row| row.get(key)).copied();
        if nonce <= existing.unwrap_or(0) {
            return Err(invalid());
        }
        let count = capacity
            .checked_add(usize::from(existing.is_none()))
            .ok_or_else(invalid)?;
        let bytes = requested_btree_bytes::<String, u64>(count)
            .and_then(|bytes| bytes.checked_add(size_of::<ByKey>()))
            .and_then(|bytes| bytes.checked_add(key.len()))
            .ok_or_else(invalid)?;
        let bytes =
            previous
                .into_iter()
                .flat_map(BTreeMap::keys)
                .try_fold(bytes, |bytes, text| {
                    let copied = text
                        .len()
                        .checked_add(size_of::<u64>())
                        .and_then(|bytes| bytes.checked_mul(2))
                        .ok_or_else(invalid)?;
                    ctx.charge_work(2, copied as u64)?;
                    bytes.checked_add(text.len()).ok_or_else(invalid)
                })?;
        if bytes > maximum {
            return Err(invalid());
        }
        pay_lookup(count, key, ctx)?;
        let new_entry = key
            .len()
            .checked_add(size_of::<u64>())
            .ok_or_else(invalid)?;
        ctx.charge_work(1, new_entry as u64)?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let mut value = previous.cloned().unwrap_or_default();
        value.insert(key.to_owned(), nonce);
        pay_lookup(self.rows.len(), player, ctx)?;
        let count = self
            .rows
            .len()
            .checked_add(usize::from(!self.rows.contains_key(player)))
            .ok_or_else(invalid)?;
        pay_lookup(count, player, ctx)?;
        let nodes =
            MapGrowth::prepare::<String, Update<ByKey>, _>(count, self.nodes.as_ref(), ctx)?;
        let row = Update::new(player, Admitted::new(value, fee), ctx)?;
        Ok(PreparedNonce { row, nodes })
    }

    pub(in crate::world) fn project<C: FnMut() -> bool>(
        &self,
        base: &WorldState,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<NonceProjection<'_>>> {
        ctx.charge_work(2, 0)?;
        if !std::ptr::eq(base, self.base) || !self.memory.same_pool(ctx.memory_budget()) {
            return Err(invalid());
        }
        if self.rows.is_empty() {
            return Ok(None);
        }
        let count = self.rows.len();
        let bytes = count
            .checked_mul(size_of::<Edit<'_, ByKey>>())
            .filter(|&bytes| bytes <= maximum)
            .ok_or_else(invalid)?;
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(1, bytes as u64)?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let mut edits = Vec::with_capacity(count);
        if edits.capacity() != count {
            return Err(invalid());
        }
        for key in self.rows.keys() {
            let row = self.by_player(key, ctx)?.ok_or_else(invalid)?;
            edits.push((key.as_str(), Some(row)));
        }
        pay_projection(&base.authenticated_collect_data_last_nonces, &edits, ctx)?;
        Ok(Some(fee.retain(edits)))
    }
}
