//! Shared admission accounting for incremental storage allocations.
//!
//! A reservation must be acquired before allocating. Moving it with a buffer
//! transfers ownership without releasing capacity; an Arc must own both the
//! buffer and its reservation so eviction cannot uncharge a live reader.

#[path = "ordinary_memory.rs"]
mod ordinary;
pub use ordinary::OrdinaryReservation;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Debug)]
struct Pool {
    limit: usize,
    recovery_reserve: usize,
    used: AtomicUsize,
}

/// Clone this handle across load, commit, cache, query and transfer consumers.
#[derive(Debug, Clone)]
pub struct MemoryBudget(Arc<Pool>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryClass {
    Ordinary,
    Recovery,
}

/// Requested BTree backing bound for the repository's pinned Rust 1.96 alloc
/// implementation, excluding key/value children. Callers qualify their actual
/// layouts and include those children separately. This is not RSS accounting.
pub fn requested_btree_bytes<K, V>(entries: usize) -> Option<usize> {
    use std::mem::{align_of, size_of};
    if entries == 0 {
        return Some(0);
    }
    // B=6: eleven keys/values, parent pointer, two u16 and twelve edges.
    let alignment = align_of::<K>()
        .max(align_of::<V>())
        .max(align_of::<usize>())
        .max(2);
    let bytes = size_of::<K>()
        .checked_add(size_of::<V>())?
        .checked_mul(11)?
        .checked_add(13 * size_of::<usize>() + 4)?
        .checked_add(7 * (alignment - 1))?;
    let node = bytes.checked_add(alignment - 1)? / alignment * alignment;
    entries.checked_add(1)?.checked_mul(2)?.checked_mul(node)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryLimitExceeded {
    pub requested: usize,
    pub used: usize,
    pub admission_limit: usize,
}

impl std::fmt::Display for MemoryLimitExceeded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "memory reservation of {} bytes exceeds admission limit {} ({} used)",
            self.requested, self.admission_limit, self.used
        )
    }
}

impl std::error::Error for MemoryLimitExceeded {}

impl MemoryBudget {
    /// Recovery reserve is part of the total limit, never extra capacity.
    pub fn new(limit: usize, recovery_reserve: usize) -> Result<Self, &'static str> {
        if recovery_reserve > limit {
            return Err("recovery reserve exceeds total memory limit");
        }
        Ok(Self(Arc::new(Pool {
            limit,
            recovery_reserve,
            used: AtomicUsize::new(0),
        })))
    }

    pub fn used(&self) -> usize {
        self.0.used.load(Ordering::Acquire)
    }

    pub fn same_pool(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Nonblocking admission avoids deadlock while an operation holds pages.
    /// Callers reserve their complete next allocation before expanding work.
    pub fn reserve(
        &self,
        bytes: usize,
        class: MemoryClass,
    ) -> Result<MemoryReservation, MemoryLimitExceeded> {
        self.admit(bytes, class)?;
        Ok(MemoryReservation {
            pool: self.0.clone(),
            bytes,
            retained: None,
        })
    }

    #[inline]
    fn admit(&self, bytes: usize, class: MemoryClass) -> Result<(), MemoryLimitExceeded> {
        let limit = match class {
            MemoryClass::Ordinary => self.0.limit - self.0.recovery_reserve,
            MemoryClass::Recovery => self.0.limit,
        };
        self.0
            .used
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                used.checked_add(bytes).filter(|next| *next <= limit)
            })
            .map_err(|used| MemoryLimitExceeded {
                requested: bytes,
                used,
                admission_limit: limit,
            })?;
        Ok(())
    }

    /// Admit a transient frame against the live ordinary limit. The caller
    /// keeps the pool alive. Buffers that escape still need an owned lease.
    #[inline]
    pub fn borrow_ordinary_frame(
        &self,
        bytes: usize,
    ) -> Result<BorrowedOrdinaryFrame<'_>, MemoryLimitExceeded> {
        self.admit(bytes, MemoryClass::Ordinary)?;
        Ok(BorrowedOrdinaryFrame {
            used: &self.0.used,
            bytes,
        })
    }

    /// Admit an ordinary zero-byte floor for a borrowed scope. Recovery can
    /// already have taken the pool over the ordinary limit. Keep both atomic
    /// operations, without creating an owned or transferable reservation.
    #[inline]
    pub fn borrow_ordinary_zero(&self) -> Result<BorrowedZeroFloor<'_>, MemoryLimitExceeded> {
        self.admit(0, MemoryClass::Ordinary)?;
        Ok(BorrowedZeroFloor(&self.0.used))
    }
}

/// A scoped frame cannot split, retain an owner, or transfer its charge.
/// Keep the guard alive until the frame is released.
#[derive(Debug)]
pub struct BorrowedOrdinaryFrame<'a> {
    used: &'a AtomicUsize,
    bytes: usize,
}

impl Drop for BorrowedOrdinaryFrame<'_> {
    #[inline]
    fn drop(&mut self) {
        self.used.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}

/// A comparison operand for a sequence of zero-byte admissions. It never
/// represents a reservation. Even a hint from a different pool must match
/// this pool's current counter and satisfy this pool's ordinary limit.
#[derive(Default)]
pub struct OrdinaryZeroHint {
    expected: Option<usize>,
    changes: u64,
}

impl OrdinaryZeroHint {
    /// Counter mismatches, excluding spurious weak failures. None until
    /// the first successful admission. Does not measure all contention.
    pub fn observed_changes(&self) -> Option<u64> {
        self.expected.map(|_| self.changes)
    }

    #[inline]
    pub fn borrow<'a>(
        &mut self,
        budget: &'a MemoryBudget,
    ) -> Result<BorrowedZeroFloor<'a>, MemoryLimitExceeded> {
        let pool = &budget.0;
        let limit = pool.limit - pool.recovery_reserve;
        let mut used = self
            .expected
            .filter(|&n| n <= limit)
            .unwrap_or_else(|| budget.used());
        loop {
            if used > limit {
                return Err(MemoryLimitExceeded {
                    requested: 0,
                    used,
                    admission_limit: limit,
                });
            }
            // Retain the original successful RMW and the guard's release.
            // A concurrent change supplies a fresh Acquire observation.
            match pool
                .used
                .compare_exchange_weak(used, used, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => {
                    self.expected = Some(used);
                    return Ok(BorrowedZeroFloor(&pool.used));
                }
                Err(actual) => {
                    if actual != used {
                        self.changes = self.changes.saturating_add(1);
                    }
                    used = actual;
                }
            }
        }
    }
}

/// The pool must outlive the scope. This cannot own, split or hand off bytes.
#[derive(Debug)]
pub struct BorrowedZeroFloor<'a>(&'a AtomicUsize);

impl Drop for BorrowedZeroFloor<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(0, Ordering::AcqRel);
    }
}

/// Unique ownership prevents duplicate releases. Share an Arc of the complete
/// charged allocation, never clone the reservation separately from its data.
#[derive(Debug)]
pub struct MemoryReservation {
    pool: Arc<Pool>,
    bytes: usize,
    retained: Option<Arc<RetainedOwner>>,
}

struct RetainedOwner {
    owner: Option<Arc<dyn Send + Sync>>,
    pool: Arc<Pool>,
    returned: AtomicUsize,
}
impl std::fmt::Debug for RetainedOwner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RetainedOwner").finish_non_exhaustive()
    }
}
impl Drop for RetainedOwner {
    fn drop(&mut self) {
        // A domain owner may block while releasing its real resource. Capacity
        // stays charged until that final drop has completed.
        drop(self.owner.take());
        self.pool
            .used
            .fetch_sub(*self.returned.get_mut(), Ordering::AcqRel);
    }
}

/// Charged Arc allocation/control for one retained-owner escrow (including
/// alignment allowance); excluded from the returned usable byte count.
pub const RETAINED_OWNER_METADATA_BYTES: usize =
    std::mem::size_of::<RetainedOwner>() + 4 * std::mem::size_of::<usize>();

impl MemoryReservation {
    /// Check the actual allocation pool without exposing or duplicating its charge.
    pub fn uses_budget(&self, budget: &MemoryBudget) -> bool {
        Arc::ptr_eq(&self.pool, &budget.0)
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Retain an opaque owner and every split charge until the last descendant
    /// drops, including zero-byte descendants. This grants no memory class or
    /// authority. Its escrow metadata is deducted before allocation; the owner
    /// itself must already be charged by its domain factory.
    /// Attaching a second owner is rejected without releasing the first.
    pub fn with_retained_owner(mut self, owner: Arc<dyn Send + Sync>) -> Result<Self, Self> {
        if self.retained.is_some() || self.bytes < RETAINED_OWNER_METADATA_BYTES {
            return Err(self);
        }
        self.bytes -= RETAINED_OWNER_METADATA_BYTES;
        self.retained = Some(Arc::new(RetainedOwner {
            owner: Some(owner),
            pool: self.pool.clone(),
            returned: AtomicUsize::new(RETAINED_OWNER_METADATA_BYTES),
        }));
        Ok(self)
    }

    /// Tests owner identity, never accepting a foreign charge as its authority.
    pub fn retains_owner(&self, owner: &Arc<dyn Send + Sync>) -> bool {
        self.retained.as_ref().is_some_and(|r| {
            r.owner
                .as_ref()
                .is_some_and(|held| Arc::ptr_eq(held, owner))
        })
    }

    /// Combine already admitted charges from the same pool without releasing
    /// capacity between phases. Errors leave both reservations unchanged.
    pub fn merge(&mut self, other: &mut Self) -> Result<(), &'static str> {
        if !Arc::ptr_eq(&self.pool, &other.pool) {
            return Err("reservation pools differ");
        }
        if let (Some(a), Some(b)) = (&self.retained, &other.retained)
            && !Arc::ptr_eq(a, b)
        {
            return Err("reservation retained owners differ");
        }
        let bytes = self
            .bytes
            .checked_add(other.bytes)
            .ok_or("reservation merge overflow")?;
        let retained = self.retained.as_ref().or(other.retained.as_ref()).cloned();
        self.retained = retained.clone();
        other.retained = retained;
        self.bytes = bytes;
        other.bytes = 0;
        Ok(())
    }

    /// Bind an allocation made under this reservation to its charge. Keep this
    /// complete value in caches and reader Arcs, so data cannot outlive charge.
    /// The caller must include the allocation's capacity and owned children,
    /// and use retained types whose shared methods cannot grow or detach that
    /// allocation through interior mutability. This is admission accounting,
    /// not an allocator or a sandbox for arbitrary `T` implementations.
    pub fn retain<T>(self, value: T) -> ReservedValue<T> {
        ReservedValue {
            value,
            reservation: self,
        }
    }

    /// Partition a charge for independently retained output and scratch data.
    pub fn split(&mut self, bytes: usize) -> Result<Self, &'static str> {
        if bytes > self.bytes {
            return Err("reservation split exceeds owned bytes");
        }
        self.bytes -= bytes;
        Ok(Self {
            pool: self.pool.clone(),
            bytes,
            retained: self.retained.clone(),
        })
    }
}

/// Move-only decoded graph; the value is destroyed before its charge.
#[derive(Debug)]
// Consumer transfer migration: #8336.
pub struct PaidValue<T> {
    value: Option<T>,
    fee: MemoryReservation,
}

impl<T> PaidValue<T> {
    pub(crate) fn new(value: T, fee: MemoryReservation) -> Self {
        Self {
            value: Some(value),
            fee,
        }
    }

    pub fn value(&self) -> &T {
        self.value.as_ref().expect("paid value")
    }

    pub fn reserved_bytes(&self) -> usize {
        self.fee.bytes()
    }

    pub fn uses_budget(&self, budget: &MemoryBudget) -> bool {
        self.fee.uses_budget(budget)
    }

    pub fn retain(self) -> ReservedValue<T> {
        let Self { value, fee } = self;
        fee.retain(value.expect("paid value"))
    }

    /// The trusted destination owner must have already admitted its backing
    /// storage, and must drop the destination values before its reservation.
    pub fn append_into_preallocated_vec(
        mut self,
        values: &mut Vec<T>,
        target_fee: &mut MemoryReservation,
    ) -> Result<(), &'static str> {
        if values.len() == values.capacity() {
            return Err("paid destination capacity");
        }
        target_fee.merge(&mut self.fee)?;
        values.push(self.value.take().expect("paid value"));
        Ok(())
    }

    /// The trusted destination owner admits its key, tree nodes and comparison
    /// work before this call. This is not an allocator for arbitrary Ord/T.
    pub fn insert_unique_btree<K: Ord>(
        mut self,
        key: K,
        values: &mut std::collections::BTreeMap<K, T>,
        target_fee: &mut MemoryReservation,
    ) -> Result<(), &'static str> {
        if values.contains_key(&key) {
            return Err("duplicate paid destination key");
        }
        target_fee.merge(&mut self.fee)?;
        values.insert(key, self.value.take().expect("paid value"));
        Ok(())
    }
}

/// Exposes shared access only; retained types must obey `retain`'s no-growth
/// and no-detachment contract. Field order drops data before returning capacity.
#[derive(Debug)]
pub struct ReservedValue<T> {
    value: T,
    reservation: MemoryReservation,
}

impl<T> ReservedValue<T> {
    pub fn reserved_bytes(&self) -> usize {
        self.reservation.bytes()
    }

    pub fn uses_budget(&self, budget: &MemoryBudget) -> bool {
        Arc::ptr_eq(&self.reservation.pool, &budget.0)
    }
}

impl<T> std::ops::Deref for ReservedValue<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.value
    }
}

impl Drop for MemoryReservation {
    fn drop(&mut self) {
        if let Some(retained) = &self.retained {
            retained.returned.fetch_add(self.bytes, Ordering::AcqRel);
        } else {
            self.pool.used.fetch_sub(self.bytes, Ordering::AcqRel);
        }
    }
}

#[cfg(test)]
#[path = "memory_budget_tests.rs"]
mod tests;
