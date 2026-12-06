//! Prepared stable-key maps: values stay in World until the Ready move.
use super::{ControlPageContext, PagedActionError, add, mul};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, requested_btree_bytes};
use std::{collections::BTreeMap, mem::size_of};

/// Ordered alongside the actual World map. None denotes pre-existing Hot data,
/// never an assertion that new values require no charge.
#[derive(Default)]
pub(in super::super) struct MapAllocations {
    values: Vec<(String, Option<MemoryReservation>)>,
    values_fee: Option<MemoryReservation>,
    structure_fee: Option<MemoryReservation>,
}
/// The new V must already have its complete dynamic graph admitted. Its key is
/// admitted independently as part of the exact key/node skeleton below.
pub(in super::super) struct Admitted<V> {
    pub(super) value: V,
    pub(super) fee: MemoryReservation,
}
pub(in super::super) struct Update<V> {
    pub(super) key: String,
    pub(super) value: V,
    pub(super) fee: MemoryReservation,
    pub(super) _key_fee: MemoryReservation,
}
impl<V> Admitted<V> {
    pub(in super::super) fn new(value: V, fee: MemoryReservation) -> Self {
        Self { value, fee }
    }
}
impl<V> Update<V> {
    pub(in super::super) fn new<C: FnMut() -> bool>(
        key: &str,
        admitted: Admitted<V>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, PagedActionError> {
        ctx.qualify_owned_control_allocations()?;
        if !admitted.fee.uses_budget(ctx.memory_budget()) {
            return Err(PagedActionError::Invalid("command value fee pool"));
        }
        ctx.charge_work(1, key.len() as u64)?;
        let key_fee = ctx
            .memory_budget()
            .reserve(key.len(), MemoryClass::Ordinary)?;
        let key = key.to_owned();
        Ok(Self {
            key,
            value: admitted.value,
            fee: admitted.fee,
            _key_fee: key_fee,
        })
    }
}
// Qualified std BTree nodes have at most 11 keys plus a node visit; every non-leaf has at
// least two children. bit_length(count) therefore bounds visited levels.
pub(super) fn tree_comparisons(count: usize, calls: usize) -> Result<usize, PagedActionError> {
    let depth = (usize::BITS - count.max(1).leading_zeros()) as usize;
    mul(mul(12, depth)?, calls)
}

/// The update carrier's heap is admitted before construction, independently
/// of each value/key graph. It never grows during collection or installation.
pub(in super::super) struct Updates<V> {
    values: Vec<Update<V>>,
    fee: MemoryReservation,
}
impl<V> Updates<V> {
    pub(in super::super) fn new<C: FnMut() -> bool>(
        capacity: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, PagedActionError> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(1, 0)?;
        let fee = ctx.memory_budget().reserve(
            mul(capacity, size_of::<Update<V>>())?,
            MemoryClass::Ordinary,
        )?;
        let values = Vec::with_capacity(capacity);
        if values.capacity() != capacity {
            return Err(PagedActionError::Invalid("command update Vec capacity"));
        }
        Ok(Self { values, fee })
    }
    pub(in super::super) fn push(&mut self, value: Update<V>) -> Result<(), PagedActionError> {
        if self.values.len() == self.values.capacity() {
            return Err(PagedActionError::Invalid("command update capacity"));
        }
        self.values.push(value);
        Ok(())
    }
}

pub(in super::super) struct PreparedMap<V> {
    skeleton: BTreeMap<String, V>,
    old_positions: Vec<usize>,
    values: Vec<(String, Option<MemoryReservation>)>,
    // Preserve the single-proposal path used by the existing audit fee split.
    pub(super) update: Option<Update<V>>,
    update_position: usize,
    additional: Vec<Update<V>>,
    additional_positions: Vec<usize>,
    structure_fee: MemoryReservation,
    values_fee: MemoryReservation,
    _positions_fee: MemoryReservation,
    _updates_fee: Option<MemoryReservation>,
}
impl<V> PreparedMap<V> {
    pub(super) fn updates_mut(&mut self) -> impl Iterator<Item = &mut Update<V>> {
        self.update.iter_mut().chain(&mut self.additional)
    }
    pub(super) fn proposal(&self) -> (&str, &V) {
        assert!(self.additional.is_empty(), "single command proposal");
        let update = self.update.as_ref().expect("prepared command proposal");
        (&update.key, &update.value)
    }
    pub(in super::super) fn prepare<C: FnMut() -> bool>(
        base: &BTreeMap<String, V>,
        update: Update<V>,
        empty: fn() -> V,
        previous: &MapAllocations,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, PagedActionError> {
        Self::prepare_inner(base, update, None, empty, previous, ctx)
    }
    pub(in super::super) fn prepare_many<C: FnMut() -> bool>(
        base: &BTreeMap<String, V>,
        mut updates: Updates<V>,
        empty: fn() -> V,
        previous: &MapAllocations,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, PagedActionError> {
        if !updates.fee.uses_budget(ctx.memory_budget()) || updates.values.is_empty() {
            return Err(PagedActionError::Invalid("command update carrier"));
        }
        ctx.charge_work(updates.values.len() as u64, 0)?;
        let first = updates.values.remove(0);
        Self::prepare_inner(base, first, Some(updates), empty, previous, ctx)
    }
    fn prepare_inner<C: FnMut() -> bool>(
        base: &BTreeMap<String, V>,
        update: Update<V>,
        more: Option<Updates<V>>,
        empty: fn() -> V,
        previous: &MapAllocations,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, PagedActionError> {
        ctx.qualify_owned_control_allocations()?;
        let additional = more.as_ref().map_or(&[][..], |v| v.values.as_slice());
        let updates = std::iter::once(&update).chain(additional);
        ctx.charge_work(add(additional.len(), 2)? as u64, 0)?;
        let mut previous_key: Option<&str> = None;
        for item in updates.clone() {
            if !item.fee.uses_budget(ctx.memory_budget())
                || !item._key_fee.uses_budget(ctx.memory_budget())
            {
                return Err(PagedActionError::Invalid("command allocation ledger"));
            }
            if let Some(key) = previous_key {
                ctx.charge_work(1, add(key.len(), item.key.len())? as u64)?;
                if key >= item.key.as_str() {
                    return Err(PagedActionError::Invalid("command update key order"));
                }
            }
            previous_key = Some(&item.key);
        }
        ctx.charge_work(previous.values.len() as u64, 0)?;
        for (_, fee) in &previous.values {
            if fee
                .as_ref()
                .is_some_and(|f| !f.uses_budget(ctx.memory_budget()))
            {
                return Err(PagedActionError::Invalid("command allocation ledger pool"));
            }
        }
        for fee in [&previous.values_fee, &previous.structure_fee]
            .into_iter()
            .flatten()
        {
            if !fee.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid("command allocation ledger pool"));
            }
        }
        let update_count = add(additional.len(), 1)?;
        ctx.charge_work(add(base.len(), update_count)? as u64, 0)?;
        let mut key_bytes = 0;
        let mut longest = 0;
        for key in base
            .keys()
            .map(String::as_str)
            .chain(updates.clone().map(|u| u.key.as_str()))
        {
            ctx.charge_work(1, key.len() as u64)?;
            longest = longest.max(key.len());
        }
        ctx.charge_work(previous.values.len() as u64, 0)?;
        // Retained ledger keys can outlive an external writer replacing a key.
        // They participate in the later fee lookup and need their own byte bound.
        for (key, _) in &previous.values {
            ctx.charge_work(1, key.len() as u64)?;
            longest = longest.max(key.len());
        }
        // Membership, skeleton insertion, slot searches and old-key moves all
        // use the same pinned logarithmic tree bound, before the first lookup.
        let maximum = add(base.len(), update_count)?;
        let queries = add(base.len(), mul(update_count, 4)?)?;
        let comparisons = tree_comparisons(maximum, queries)?;
        ctx.charge_work(
            comparisons as u64,
            mul(comparisons, mul(longest, 2)?)? as u64,
        )?;
        ctx.charge_work(add(mul(add(base.len(), update_count)?, 4)?, 2)? as u64, 0)?;
        let added = updates
            .clone()
            .filter(|u| !base.contains_key(&u.key))
            .count();
        let count = add(base.len(), added)?;
        for key in base.keys() {
            key_bytes = add(key_bytes, key.len())?;
        }
        for item in updates.clone() {
            if !base.contains_key(&item.key) {
                key_bytes = add(key_bytes, item.key.len())?;
            }
        }
        let nodes = requested_btree_bytes::<String, V>(count)
            .ok_or(PagedActionError::Invalid("command tree allocation"))?;
        let structure_fee = ctx
            .memory_budget()
            .reserve(add(nodes, key_bytes)?, MemoryClass::Ordinary)?;
        let values_fee = ctx.memory_budget().reserve(
            add(
                mul(count, size_of::<(String, Option<MemoryReservation>)>())?,
                key_bytes,
            )?,
            MemoryClass::Ordinary,
        )?;
        let positions_fee = ctx.memory_budget().reserve(
            mul(add(base.len(), additional.len())?, size_of::<usize>())?,
            MemoryClass::Ordinary,
        )?;
        let mut skeleton = BTreeMap::new();
        let mut old_positions = Vec::with_capacity(base.len());
        let mut additional_positions = Vec::with_capacity(additional.len());
        let mut values = Vec::with_capacity(count);
        if old_positions.capacity() != base.len()
            || additional_positions.capacity() != additional.len()
            || values.capacity() != count
        {
            return Err(PagedActionError::Invalid("command Vec allocation"));
        }
        ctx.charge_work(add(base.len(), update_count)? as u64, key_bytes as u64)?;
        for key in base.keys() {
            skeleton.insert(key.clone(), empty());
        }
        for item in updates.clone() {
            if !skeleton.contains_key(&item.key) {
                skeleton.insert(item.key.clone(), empty());
            }
        }
        ctx.charge_work(count as u64, key_bytes as u64)?;
        for key in skeleton.keys() {
            values.push((key.clone(), None));
        }
        let position_queries = add(base.len(), update_count)?;
        let positions = tree_comparisons(count, position_queries)?;
        let fee_search = if previous.values.is_empty() {
            0
        } else {
            tree_comparisons(previous.values.len(), base.len())?
        };
        let replace_search = tree_comparisons(update_count, base.len())?;
        let install = add(
            add(tree_comparisons(count, position_queries)?, fee_search)?,
            replace_search,
        )?;
        let comparisons = add(positions, install)?;
        ctx.charge_work(
            add(comparisons, add(count, previous.values.len())?)? as u64,
            mul(comparisons, mul(longest, 2)?)? as u64,
        )?;
        for key in base.keys() {
            old_positions.push(
                values
                    .binary_search_by(|(k, _)| k.cmp(key))
                    .expect("prepared old slot"),
            );
        }
        let update_position = values
            .binary_search_by(|(k, _)| k.cmp(&update.key))
            .expect("prepared update slot");
        for item in additional {
            additional_positions.push(
                values
                    .binary_search_by(|(k, _)| k.cmp(&item.key))
                    .expect("prepared update slot"),
            );
        }
        let (additional, updates_fee) =
            more.map_or((Vec::new(), None), |v| (v.values, Some(v.fee)));
        Ok(Self {
            skeleton,
            old_positions,
            values,
            update: Some(update),
            update_position,
            additional,
            additional_positions,
            structure_fee,
            values_fee,
            _positions_fee: positions_fee,
            _updates_fee: updates_fee,
        })
    }
    pub(in super::super) fn install(
        mut self,
        target: &mut BTreeMap<String, V>,
        previous: &mut MapAllocations,
    ) {
        let update = self.update.take().expect("prepared command update");
        let mut old_fees = std::mem::take(&mut previous.values);
        for ((key, value), &position) in std::mem::take(target).into_iter().zip(&self.old_positions)
        {
            let fee = old_fees
                .binary_search_by(|(old_key, _)| old_key.as_str().cmp(&key))
                .ok()
                .and_then(|i| old_fees[i].1.take());
            if key == update.key
                || self
                    .additional
                    .binary_search_by(|u| u.key.cmp(&key))
                    .is_ok()
            {
                drop(value);
                drop(fee);
            } else {
                *self.skeleton.get_mut(&key).expect("prepared old key") = value;
                self.values[position].1 = fee;
            }
            drop(key);
        }
        drop(old_fees);
        *self
            .skeleton
            .get_mut(&update.key)
            .expect("prepared new key") = update.value;
        self.values[self.update_position].1 = Some(update.fee);
        for (item, position) in self.additional.into_iter().zip(self.additional_positions) {
            *self.skeleton.get_mut(&item.key).expect("prepared new key") = item.value;
            self.values[position].1 = Some(item.fee);
        }
        *target = self.skeleton;
        previous.values = self.values;
        previous.values_fee = Some(self.values_fee);
        previous.structure_fee = Some(self.structure_fee);
    }
}

#[cfg(test)]
#[path = "paged_command_maps_tests.rs"]
mod tests;
