//! One admitted shared control allocation, with no separate Arc allocation.
use super::{Account, AllocationLease, Backing, Error};
use oasis7_proto::memory_budget::{MemoryBudget, OrdinaryReservation};
use std::{
    alloc::{Layout, alloc},
    mem::{ManuallyDrop, size_of},
    ops::Deref,
    ptr::NonNull,
    sync::atomic::{AtomicUsize, Ordering},
};

#[repr(C)]
struct Inner<T> {
    strong: AtomicUsize,
    value: ManuallyDrop<T>,
    fee: ManuallyDrop<AllocationLease>,
}

/// Shares an already owned graph. Its root fee covers the actual control block
/// and inline value, never independently allocated children of T.
pub struct Shared<T> {
    ptr: NonNull<Inner<T>>,
}
// SAFETY: immutable shared access, atomic count, and final exclusive destruction.
unsafe impl<T: Send + Sync> Send for Shared<T> {}
unsafe impl<T: Send + Sync> Sync for Shared<T> {}
impl<T> Shared<T> {
    pub fn try_new<E>(
        budget: &MemoryBudget,
        value: T,
        work: impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<Self, (Error<E>, T)> {
        Self::try_new_in(&Account::from_parent(budget), value, work)
    }
    pub fn try_new_in<E>(
        account: &Account,
        value: T,
        mut work: impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<Self, (Error<E>, T)> {
        let layout = Layout::new::<Inner<T>>();
        let Some(write_work) = layout.size().checked_mul(2) else {
            return Err((Error::Layout, value));
        };
        if let Err(error) = work(1, write_work as u64) {
            return Err((Error::Work(error), value));
        }
        let fee = match account.acquire(layout, &mut work) {
            Ok(fee) => fee,
            Err(error) => return Err((error, value)),
        };
        let Some(ptr) = Self::allocate(layout) else {
            return Err((Error::Allocator, value));
        };
        Ok(Self::install(ptr, value, fee))
    }
    /// Native root allocation from an already Ordinary producer credit.
    /// Work, pool or allocator refusal returns the value and leaves credit intact.
    pub fn try_new_funded<E>(
        parent: &MemoryBudget,
        credit: &mut OrdinaryReservation,
        value: T,
        work: impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<Self, (Error<E>, T)> {
        Self::try_new_funded_with(parent, credit, value, work, Self::allocate)
    }
    fn try_new_funded_with<E>(
        parent: &MemoryBudget,
        credit: &mut OrdinaryReservation,
        value: T,
        mut work: impl FnMut(u64, u64) -> Result<(), E>,
        allocate: impl FnOnce(Layout) -> Option<NonNull<Inner<T>>>,
    ) -> Result<Self, (Error<E>, T)> {
        let layout = Layout::new::<Inner<T>>();
        let Some(bytes) = layout
            .size()
            .checked_mul(2)
            .and_then(|n| n.checked_add(4 * size_of::<AllocationLease>()))
        else {
            return Err((Error::Layout, value));
        };
        if let Err(error) = work(4, bytes as u64) {
            return Err((Error::Work(error), value));
        }
        if !credit.uses_budget(parent) {
            return Err((Error::ForeignPool, value));
        }
        let available = credit.bytes();
        let Ok(mut fee) = credit.split(layout.size()) else {
            return Err((
                Error::Capacity {
                    requested: layout.size(),
                    available,
                },
                value,
            ));
        };
        let Some(ptr) = allocate(layout) else {
            // The reservation came from this exact producer. Restore its
            // usable bytes for retry instead of refunding them to the parent.
            credit.merge(&mut fee).expect("same producer credit");
            return Err((Error::Allocator, value));
        };
        Ok(Self::install(
            ptr,
            value,
            AllocationLease::from_ordinary(layout, fee),
        ))
    }
    fn allocate(layout: Layout) -> Option<NonNull<Inner<T>>> {
        // SAFETY: both callers take the nonzero layout of Inner<T>.
        NonNull::new(unsafe { alloc(layout) }).map(NonNull::cast)
    }
    fn install(ptr: NonNull<Inner<T>>, value: T, fee: AllocationLease) -> Self {
        // SAFETY: exact allocation and alignment for the initialized Inner.
        unsafe {
            ptr.as_ptr().write(Inner {
                strong: AtomicUsize::new(1),
                value: ManuallyDrop::new(value),
                fee: ManuallyDrop::new(fee),
            })
        };
        Self { ptr }
    }
    #[cfg(target_os = "linux")]
    pub(super) fn allocation_size() -> usize {
        Layout::new::<Inner<T>>().size()
    }
    pub fn try_clone<E>(
        &self,
        mut work: impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<Self, Error<E>> {
        work(1, (2 * size_of::<usize>()) as u64).map_err(Error::Work)?;
        // SAFETY: this live handle keeps the allocation alive throughout CAS.
        let inner = unsafe { self.ptr.as_ref() };
        inner
            .strong
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
                count
                    .checked_add(1)
                    .filter(|next| *next <= isize::MAX as usize)
            })
            .map_err(|_| Error::ReferenceCount)?;
        Ok(Self { ptr: self.ptr })
    }
    pub fn root_uses_budget(&self, budget: &MemoryBudget) -> bool {
        self.root_lease().uses_parent(budget)
    }
    pub(super) fn root_lease(&self) -> &AllocationLease {
        // SAFETY: this borrow keeps a live handle. The root fee is immutable
        // until the final reference drops and cannot be moved through &self.
        unsafe { &self.ptr.as_ref().fee }
    }
}
impl<T> Deref for Shared<T> {
    type Target = T;
    fn deref(&self) -> &T {
        // SAFETY: handle keeps initialized immutable T alive.
        unsafe { &self.ptr.as_ref().value }
    }
}
impl<T> Drop for Shared<T> {
    fn drop(&mut self) {
        // SAFETY: this handle owns one reference; only the last reference frees.
        let inner = unsafe { self.ptr.as_ref() };
        if inner.strong.fetch_sub(1, Ordering::Release) != 1 {
            return;
        }
        std::sync::atomic::fence(Ordering::Acquire);
        // Move the non-clone fee into a local backing guard BEFORE T::drop.
        // If T panics, the guard still frees allocation before refunding fee.
        let fee = unsafe { ManuallyDrop::take(&mut (*self.ptr.as_ptr()).fee) };
        let _backing = Backing {
            ptr: self.ptr.cast(),
            layout: Layout::new::<Inner<T>>(),
            _fee: fee,
        };
        // SAFETY: last reference; value is initialized and destroyed once.
        unsafe { ManuallyDrop::drop(&mut (*self.ptr.as_ptr()).value) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_proto::memory_budget::MemoryClass;
    use std::convert::Infallible;
    fn work(_: u64, _: u64) -> Result<(), Infallible> {
        Ok(())
    }
    #[test]
    fn shared_buffer_survives_source_drop_and_releases_both_actual_backings_last() {
        let pool = MemoryBudget::new(4096, 0).unwrap();
        let mut buffer = crate::Buffer::new(&pool);
        buffer.try_push(7u64, work).unwrap();
        let shared =
            Shared::try_new(&pool, buffer, work).unwrap_or_else(|_| panic!("shared buffer"));
        let n = pool.used();
        assert_eq!(n, 8 + Layout::new::<Inner<crate::Buffer<u64>>>().size());
        let clone = shared.try_clone(work).unwrap();
        assert_eq!(pool.used(), n);
        drop(shared);
        assert_eq!(clone.as_slice(), &[7]);
        assert_eq!(pool.used(), n);
        drop(clone);
        assert_eq!(pool.used(), 0);
    }
    #[test]
    fn ordinary_producer_credit_funds_exact_shared_root_before_allocation() {
        let n = Layout::new::<Inner<u64>>().size();
        for available in [0, n - 1, n] {
            let pool = MemoryBudget::new(4096, 0).unwrap();
            let mut credit = pool.reserve_ordinary(available).unwrap();
            let result = Shared::try_new_funded(&pool, &mut credit, 73u64, work);
            if available < n {
                assert!(
                    matches!(result,Err((Error::Capacity {requested,available:actual},73)) if requested==n&&actual==available)
                );
                assert_eq!(credit.bytes(), available);
                drop(credit);
                assert_eq!(pool.used(), 0);
            } else {
                let value = result.unwrap();
                assert_eq!(*value, 73);
                assert_eq!(credit.bytes(), 0);
                drop(credit);
                assert_eq!(pool.used(), n);
                drop(value);
                assert_eq!(pool.used(), 0);
            }
        }
    }
    #[test]
    fn allocator_refusal_restores_exact_producer_credit_for_retry() {
        let needed = Layout::new::<Inner<u64>>().size();
        let pool = MemoryBudget::new(needed, 0).unwrap();
        let mut credit = pool.reserve_ordinary(needed).unwrap();
        let failed = Shared::try_new_funded_with(&pool, &mut credit, 73u64, work, |layout| {
            assert_eq!(layout, Layout::new::<Inner<u64>>());
            assert_eq!(pool.used(), needed);
            None
        });
        assert!(matches!(failed, Err((Error::Allocator, 73))));
        assert_eq!((credit.bytes(), pool.used()), (needed, needed));
        let value = Shared::try_new_funded(&pool, &mut credit, 73u64, work).unwrap();
        assert_eq!((*value, credit.bytes()), (73, 0));
        drop(value);
        assert_eq!(pool.used(), 0);
    }

    #[test]
    fn foreign_or_cancelled_ordinary_credit_never_becomes_a_shared_root() {
        let pool = MemoryBudget::new(4096, 0).unwrap();
        let foreign = MemoryBudget::new(4096, 0).unwrap();
        let n = Layout::new::<Inner<u64>>().size();
        let mut credit = foreign.reserve_ordinary(n).unwrap();
        assert!(matches!(
            Shared::try_new_funded(&pool, &mut credit, 73u64, work),
            Err((Error::ForeignPool, 73))
        ));
        assert_eq!((pool.used(), credit.bytes()), (0, n));
        let mut local = pool.reserve_ordinary(n).unwrap();
        assert!(matches!(
            Shared::try_new_funded(&pool, &mut local, 73u64, |_, _| Err("cancelled")),
            Err((Error::Work("cancelled"), 73))
        ));
        assert_eq!(local.bytes(), n);
        drop(credit);
        drop(local);
        assert_eq!((pool.used(), foreign.used()), (0, 0));
    }

    #[test]
    fn rejected_shared_root_returns_the_still_funded_child_to_its_owner() {
        let root = Layout::new::<Inner<crate::Buffer<u64>>>().size();
        let pool = MemoryBudget::new(8 + root - 1, 0).unwrap();
        let mut buffer = crate::Buffer::new(&pool);
        buffer.try_push(9u64, work).unwrap();
        let (error, buffer) = match Shared::try_new(&pool, buffer, work) {
            Ok(_) => panic!("root must be refused before allocation"),
            Err(error) => error,
        };
        assert_eq!(
            error,
            Error::Memory {
                cause: oasis7_proto::memory_budget::MemoryLimitExceeded {
                    requested: root,
                    used: 8,
                    admission_limit: 8 + root - 1,
                },
                class: MemoryClass::Ordinary,
            }
        );
        assert_eq!(buffer.as_slice(), &[9]);
        assert_eq!(pool.used(), 8);
        drop(buffer);
        assert_eq!(pool.used(), 0);
    }

    #[test]
    fn failed_clone_work_or_count_never_changes_the_existing_reference() {
        let pool = MemoryBudget::new(4096, 0).unwrap();
        let shared = Shared::try_new(&pool, 7u64, work).unwrap();
        assert!(matches!(
            shared.try_clone(|_, _| Err("cancelled")),
            Err(Error::Work("cancelled"))
        ));
        // Test-only counterfactual exercises the overflow boundary without
        // creating isize::MAX references or leaving an inflated refcount.
        unsafe { shared.ptr.as_ref() }
            .strong
            .store(isize::MAX as usize, Ordering::Relaxed);
        assert!(matches!(shared.try_clone(work), Err(Error::ReferenceCount)));
        assert_eq!(
            unsafe { shared.ptr.as_ref() }
                .strong
                .load(Ordering::Relaxed),
            isize::MAX as usize
        );
        unsafe { shared.ptr.as_ref() }
            .strong
            .store(1, Ordering::Relaxed);
        drop(shared);
        assert_eq!(pool.used(), 0);
    }
    struct Panics;
    impl Drop for Panics {
        fn drop(&mut self) {
            panic!("intentional shared element destructor panic")
        }
    }
    #[test]
    fn shared_root_deallocates_and_refunds_if_the_last_value_panics() {
        let pool = MemoryBudget::new(4096, 0).unwrap();
        let shared = Shared::try_new(&pool, Panics, work).unwrap_or_else(|_| panic!("construct"));
        assert!(pool.used() > 0);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(shared)));
        assert!(result.is_err());
        assert_eq!(pool.used(), 0);
    }
}
