//! One admitted shared control allocation, with no separate Arc allocation.
use super::{Backing, Error};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};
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
    fee: ManuallyDrop<MemoryReservation>,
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
        mut work: impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<Self, (Error<E>, T)> {
        let layout = Layout::new::<Inner<T>>();
        let Some(write_work) = layout.size().checked_mul(2) else {
            return Err((Error::Layout, value));
        };
        if let Err(error) = work(1, write_work as u64) {
            return Err((Error::Work(error), value));
        }
        let fee = match budget.reserve(layout.size(), MemoryClass::Ordinary) {
            Ok(fee) => fee,
            Err(cause) => {
                return Err((
                    Error::Memory {
                        cause,
                        class: MemoryClass::Ordinary,
                    },
                    value,
                ));
            }
        };
        // SAFETY: Inner includes an atomic count, so layout is nonzero. No
        // callbacks or panicking observation intervene before owner installation.
        let Some(ptr) = NonNull::new(unsafe { alloc(layout) }).map(NonNull::cast::<Inner<T>>)
        else {
            return Err((Error::Allocator, value));
        };
        // SAFETY: exact allocation and alignment for the initialized Inner.
        unsafe {
            ptr.as_ptr().write(Inner {
                strong: AtomicUsize::new(1),
                value: ManuallyDrop::new(value),
                fee: ManuallyDrop::new(fee),
            })
        };
        Ok(Self { ptr })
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
        // SAFETY: live handle; fee is immutable until the last reference drops.
        unsafe { self.ptr.as_ref().fee.uses_budget(budget) }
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
