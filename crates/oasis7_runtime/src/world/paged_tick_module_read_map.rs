//! Borrowed reads for the native module maps. DATA only, no selection authority.
use crate::world::paged_actions::commands::authorization::Update;
use crate::world::paged_actions::commands::authorization::read_view::LatestMapFee;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryReservation};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, btree_map},
    iter::Peekable,
};

type ReadResult<T, Q> = std::result::Result<T, <Q as ReadBudget>::Error>;

/// The actual consumer supplies its control and pool checks. A Hot caller uses
/// only Base; no no-op implementation here can qualify a paid delta.
pub(in crate::world) trait ReadBudget {
    type Error;
    fn work(&mut self, visits: u64, bytes: u64) -> std::result::Result<(), Self::Error>;
    fn invalid(&mut self, reason: &'static str) -> Self::Error;
    fn check_fee(&mut self, fee: &MemoryReservation) -> std::result::Result<(), Self::Error>;
    fn memory_budget(&self) -> Option<&MemoryBudget>;
}

pub(super) struct ModuleReadDelta<'a, O> {
    pub(super) map: &'a BTreeMap<String, Update<Option<O>>>,
    pub(super) nodes: &'a LatestMapFee,
}
impl<O> Copy for ModuleReadDelta<'_, O> {}
impl<O> Clone for ModuleReadDelta<'_, O> {
    fn clone(&self) -> Self {
        *self
    }
}

pub(super) struct ModuleReadMap<'a, B, O, V: ?Sized> {
    base: &'a BTreeMap<String, B>,
    delta: Option<ModuleReadDelta<'a, O>>,
    base_value: for<'v> fn(&'v B) -> &'v V,
    owned_value: for<'v> fn(&'v O) -> &'v V,
}
impl<'a, B: 'a, O: 'a, V: ?Sized + 'a> ModuleReadMap<'a, B, O, V> {
    pub(super) fn new(
        base: &'a BTreeMap<String, B>,
        delta: Option<ModuleReadDelta<'a, O>>,
        base_value: for<'v> fn(&'v B) -> &'v V,
        owned_value: for<'v> fn(&'v O) -> &'v V,
    ) -> Self {
        Self {
            base,
            delta,
            base_value,
            owned_value,
        }
    }

    pub(super) fn get<Q: ReadBudget>(
        &self,
        key: &str,
        budget: &mut Q,
        check_owned: impl FnMut(&O, &mut Q) -> ReadResult<(), Q>,
    ) -> ReadResult<Option<&'a V>, Q> {
        self.get_projected(key, budget, check_owned, self.base_value, self.owned_value)
    }

    pub(super) fn get_projected<Q: ReadBudget, T>(
        &self,
        key: &str,
        budget: &mut Q,
        mut check_owned: impl FnMut(&O, &mut Q) -> ReadResult<(), Q>,
        base_value: impl FnOnce(&'a B) -> T,
        owned_value: impl FnOnce(&'a O) -> T,
    ) -> ReadResult<Option<T>, Q> {
        if let Some(delta) = self.delta {
            nodes(delta.nodes, budget)?;
            lookup(delta.map.len(), key, budget)?;
            if let Some(row) = delta.map.get(key) {
                row_fees(row, budget)?;
                return match &row.value {
                    Some(value) => {
                        budget.work(1, 0)?;
                        check_owned(value, budget)?;
                        Ok(Some(owned_value(value)))
                    }
                    None => Ok(None),
                };
            }
        }
        lookup(self.base.len(), key, budget)?;
        Ok(self.base.get(key).map(base_value))
    }

    /// Admit actual BTree edge positioning and the full traversal's amortized
    /// cursor/node work before creating either standard iterator. Public next
    /// below separately charges each peek/next/comparison and its terminal.
    pub(super) fn iter<Q: ReadBudget>(
        &self,
        budget: &mut Q,
    ) -> ReadResult<ModuleReadIter<'a, B, O, V>, Q> {
        if let Some(delta) = self.delta {
            nodes(delta.nodes, budget)?;
        }
        iteration(self.base.len(), budget)?;
        if let Some(delta) = self.delta {
            iteration(delta.map.len(), budget)?;
        }
        Ok(ModuleReadIter {
            base: self.base.iter().peekable(),
            delta: self.delta.map(|delta| delta.map.iter().peekable()),
            nodes: self.delta.map(|delta| delta.nodes),
            base_value: self.base_value,
            owned_value: self.owned_value,
        })
    }
}

pub(super) fn nodes<Q: ReadBudget>(fee: &LatestMapFee, budget: &mut Q) -> ReadResult<(), Q> {
    budget.work(1, 0)?;
    let valid = budget
        .memory_budget()
        .is_some_and(|memory| fee.uses_budget(memory));
    if valid {
        Ok(())
    } else {
        Err(budget.invalid("module read delta pool"))
    }
}
pub(super) fn row_fees<Q: ReadBudget, O>(
    row: &Update<Option<O>>,
    budget: &mut Q,
) -> ReadResult<(), Q> {
    budget.work(2, 0)?;
    budget.check_fee(&row.fee)?;
    budget.check_fee(&row._key_fee)
}
fn iteration<Q: ReadBudget>(count: usize, budget: &mut Q) -> ReadResult<(), Q> {
    let height = (usize::BITS - count.max(1).leading_zeros()) as usize;
    let visits = count
        .checked_mul(2)
        .and_then(|n| height.checked_mul(2).and_then(|h| n.checked_add(h)))
        .and_then(|n| n.checked_add(1))
        .ok_or_else(|| budget.invalid("module read iteration work"))?;
    let visits = u64::try_from(visits).map_err(|_| budget.invalid("module read iteration work"))?;
    budget.work(visits, 0)
}
pub(super) fn lookup<Q: ReadBudget>(count: usize, key: &str, budget: &mut Q) -> ReadResult<(), Q> {
    let height = (usize::BITS - count.max(1).leading_zeros()) as usize;
    let comparisons = height
        .checked_mul(12)
        .ok_or_else(|| budget.invalid("module read lookup work"))?;
    let bytes = comparisons
        .checked_mul(key.len())
        .and_then(|n| n.checked_mul(2))
        .ok_or_else(|| budget.invalid("module read lookup bytes"))?;
    let visits =
        u64::try_from(comparisons).map_err(|_| budget.invalid("module read lookup work"))?;
    let bytes = u64::try_from(bytes).map_err(|_| budget.invalid("module read lookup bytes"))?;
    budget.work(visits, bytes)
}
fn compare<Q: ReadBudget>(a: &str, b: &str, budget: &mut Q) -> ReadResult<Ordering, Q> {
    let bytes = a
        .len()
        .checked_add(b.len())
        .ok_or_else(|| budget.invalid("module read comparison bytes"))?;
    let bytes = u64::try_from(bytes).map_err(|_| budget.invalid("module read comparison bytes"))?;
    budget.work(1, bytes)?;
    Ok(a.cmp(b))
}

type DeltaCursor<'a, O> = Peekable<btree_map::Iter<'a, String, Update<Option<O>>>>;

pub(super) struct ModuleReadIter<'a, B, O, V: ?Sized> {
    base: Peekable<btree_map::Iter<'a, String, B>>,
    delta: Option<DeltaCursor<'a, O>>,
    nodes: Option<&'a LatestMapFee>,
    base_value: for<'v> fn(&'v B) -> &'v V,
    owned_value: for<'v> fn(&'v O) -> &'v V,
}
impl<'a, B: 'a, O: 'a, V: ?Sized + 'a> ModuleReadIter<'a, B, O, V> {
    pub(super) fn next<Q: ReadBudget>(
        &mut self,
        budget: &mut Q,
        mut check_owned: impl FnMut(&O, &mut Q) -> ReadResult<(), Q>,
    ) -> ReadResult<Option<(&'a str, &'a V)>, Q> {
        if let Some(fee) = self.nodes {
            nodes(fee, budget)?;
        }
        loop {
            budget.work(1, 0)?;
            let base = self.base.peek().copied();
            let delta = if let Some(delta) = &mut self.delta {
                budget.work(1, 0)?;
                delta.peek().copied()
            } else {
                None
            };
            let (use_delta, replace_base) = match (base, delta) {
                (None, None) => return Ok(None),
                (Some(_), None) => (false, false),
                (None, Some(_)) => (true, false),
                (Some((a, _)), Some((b, _))) => match compare(a, b, budget)? {
                    Ordering::Less => (false, false),
                    Ordering::Greater => (true, false),
                    Ordering::Equal => (true, true),
                },
            };
            if use_delta {
                // Validate the actual key/value fees before exposing even a
                // tombstone. An error cannot masquerade as deletion/absence.
                let (key, row) = delta.expect("selected delta source");
                row_fees(row, budget)?;
                if let Some(value) = &row.value {
                    budget.work(1, 0)?;
                    check_owned(value, budget)?;
                }
                // Admit both advances before mutating either cursor.
                budget.work(1 + u64::from(replace_base), 0)?;
                if replace_base {
                    self.base.next();
                }
                self.delta.as_mut().expect("selected delta iterator").next();
                if let Some(value) = &row.value {
                    return Ok(Some((key.as_str(), (self.owned_value)(value))));
                }
                continue;
            }
            let (key, value) = base.expect("selected base source");
            budget.work(1, 0)?;
            self.base.next();
            return Ok(Some((key.as_str(), (self.base_value)(value))));
        }
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_tick_module_read_map_tests.rs"]
mod tests;
