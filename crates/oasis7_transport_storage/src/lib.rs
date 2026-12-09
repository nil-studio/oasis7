//! Physical transport backing admitted against the existing parent pool.
//! Element children retain their own owners; this crate never adopts bare
//! element graphs or grants protocol, World or publication authority.
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryLimitExceeded};
use std::{
    alloc::{Layout, alloc, dealloc},
    mem::size_of,
    ptr::{self, NonNull},
    slice,
};

#[derive(Debug, PartialEq, Eq)]
pub enum Error<E> {
    Work(E),
    Memory {
        cause: MemoryLimitExceeded,
        class: MemoryClass,
    },
    Layout,
    Allocator,
    ReferenceCount,
    Capacity {
        requested: usize,
        available: usize,
    },
    Poisoned,
    ForeignPool,
}

struct Backing {
    ptr: NonNull<u8>,
    layout: Layout,
    // Released only after the physical allocation has been freed.
    _fee: AllocationLease,
}
impl Backing {
    fn allocate<E>(
        account: &Account,
        layout: Layout,
        work: &mut impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<Self, Error<E>> {
        let fee = account.acquire(layout, work)?;
        // SAFETY: nonzero valid Layout; no observing callbacks or fallible work
        // occur between allocation and installing the owning Backing.
        let ptr = NonNull::new(unsafe { alloc(layout) }).ok_or(Error::Allocator)?;
        Ok(Self {
            ptr,
            layout,
            _fee: fee,
        })
    }
}
impl Drop for Backing {
    fn drop(&mut self) {
        // SAFETY: pointer came from alloc with this exact layout, and Buffer
        // destroys initialized elements before dropping this field.
        unsafe { dealloc(self.ptr.as_ptr(), self.layout) };
    }
}

/// Exact requested backing, with no bare Vec extraction or infallible growth.
/// `T` must already own any dynamic children before it is passed to try_push.
pub struct Buffer<T> {
    ptr: NonNull<T>,
    len: usize,
    cap: usize,
    backing: Option<Backing>,
    account: Account,
}
// SAFETY: ownership is exclusive like Vec; shared access exposes only &[T].
unsafe impl<T: Send> Send for Buffer<T> {}
unsafe impl<T: Sync> Sync for Buffer<T> {}
impl<T> Buffer<T> {
    pub fn new(budget: &MemoryBudget) -> Self {
        Self {
            ptr: NonNull::dangling(),
            len: 0,
            cap: if size_of::<T>() == 0 { usize::MAX } else { 0 },
            backing: None,
            account: Account::from_parent(budget),
        }
    }
    /// Consume an actual funding source; no backing exists until reservation.
    pub fn from_account(account: Account) -> Self {
        Self {
            ptr: NonNull::dangling(),
            len: 0,
            cap: if size_of::<T>() == 0 { usize::MAX } else { 0 },
            backing: None,
            account,
        }
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn capacity(&self) -> usize {
        self.cap
    }
    pub fn as_slice(&self) -> &[T] {
        // SAFETY: len initialized elements; dangling is valid for empty/ZST.
        unsafe { slice::from_raw_parts(self.ptr.as_ptr(), self.len) }
    }
    pub fn as_mut_slice(&mut self) -> &mut [T] {
        // SAFETY: exclusive owner and len initialized elements.
        unsafe { slice::from_raw_parts_mut(self.ptr.as_ptr(), self.len) }
    }
    /// Checks only this buffer backing, never arbitrary element children.
    pub fn backing_uses_budget(&self, budget: &MemoryBudget) -> bool {
        self.account.uses_parent(budget)
    }
    /// Move this existing physical backing between funding sources of the same
    /// parent. The destination pays the exact live Layout BEFORE the old source
    /// is refunded. No bytes move, no bare allocation is adopted, and element
    /// children retain their independent owners. The destination handle is
    /// returned unchanged on any failure; the original buffer remains funded.
    ///
    /// This is the header-to-IO transition primitive, not proof that a complete
    /// TLS/codec peak fits either source or that any protocol transition passed.
    pub fn try_move_backing_to<E>(
        &mut self,
        destination: Account,
        work: impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<(), (Error<E>, Account)> {
        self.prepare_backing_transfer(destination, work)?.commit();
        Ok(())
    }

    /// Stage a backing transfer alongside other live owners. A failed peer
    /// preparation can drop this value and leave the buffer and payer intact.
    pub fn prepare_backing_transfer<E>(
        &mut self,
        destination: Account,
        mut work: impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<BufferBackingTransfer<'_>, (Error<E>, Account)> {
        if let Err(error) = work(1, (2 * size_of::<Self>()) as u64) {
            return Err((Error::Work(error), destination));
        }
        if !self.account.same_parent(&destination) {
            return Err((Error::ForeignPool, destination));
        }
        let fee = match &mut self.backing {
            Some(backing) => match backing._fee.prepare_transfer(&destination, work) {
                Ok(next) => Some(next),
                Err(error) => return Err((error, destination)),
            },
            None => None,
        };
        Ok(BufferBackingTransfer {
            account: &mut self.account,
            destination,
            fee,
        })
    }
    pub fn try_reserve_exact<E>(
        &mut self,
        additional: usize,
        mut work: impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<(), Error<E>> {
        work(1, size_of::<Self>() as u64).map_err(Error::Work)?;
        let needed = self.len.checked_add(additional).ok_or(Error::Layout)?;
        if needed <= self.cap {
            return Ok(());
        }
        let layout = Layout::array::<T>(needed).map_err(|_| Error::Layout)?;
        let moved = self.len.checked_mul(size_of::<T>()).ok_or(Error::Layout)?;
        // Relocation reads each old byte and writes each replacement byte.
        let moved_work = moved.checked_mul(2).ok_or(Error::Layout)?;
        work(1, moved_work as u64).map_err(Error::Work)?;
        let next = Backing::allocate(&self.account, layout, &mut work)?;
        let next_ptr = next.ptr.cast::<T>();
        // SAFETY: distinct new allocation has space for all initialized values.
        // This relocates owners; old storage is deallocated without dropping T.
        unsafe { ptr::copy_nonoverlapping(self.ptr.as_ptr(), next_ptr.as_ptr(), self.len) };
        let old = self.backing.replace(next);
        self.ptr = next_ptr;
        self.cap = needed;
        drop(old);
        Ok(())
    }
    pub fn try_push<E>(
        &mut self,
        value: T,
        mut work: impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<(), (Error<E>, T)> {
        let Some(write_work) = size_of::<T>().checked_mul(2) else {
            return Err((Error::Layout, value));
        };
        if let Err(error) = work(1, write_work as u64) {
            return Err((Error::Work(error), value));
        }
        if let Err(error) = self.try_reserve_exact(1, work) {
            return Err((error, value));
        }
        // SAFETY: capacity was admitted and len<cap, including checked ZST len.
        unsafe { self.ptr.as_ptr().add(self.len).write(value) };
        self.len += 1;
        Ok(())
    }
}
impl<T: Copy> Buffer<T> {
    /// Copy into independently admitted backing. Source lifetime/qualification
    /// belongs to its producer; returned storage owns only its actual backing.
    pub fn try_extend_from_slice<E>(
        &mut self,
        source: &[T],
        mut work: impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<(), Error<E>> {
        let bytes = source
            .len()
            .checked_mul(size_of::<T>())
            .ok_or(Error::Layout)?;
        let copy_work = bytes.checked_mul(2).ok_or(Error::Layout)?;
        work(1, copy_work as u64).map_err(Error::Work)?;
        self.try_reserve_exact(source.len(), work)?;
        // SAFETY: source cannot alias this exclusively borrowed Buffer through
        // its safe slice API, and the destination capacity covers every copy.
        unsafe {
            ptr::copy_nonoverlapping(
                source.as_ptr(),
                self.ptr.as_ptr().add(self.len),
                source.len(),
            );
        }
        self.len += source.len();
        Ok(())
    }
}

impl Buffer<u8> {
    /// Append initialized zero bytes that can be passed to safe receive APIs.
    /// Work and replacement backing are admitted before exposing the new range.
    pub fn try_extend_zeroed<E>(
        &mut self,
        count: usize,
        mut work: impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<(), Error<E>> {
        work(1, count as u64).map_err(Error::Work)?;
        self.try_reserve_exact(count, work)?;
        // SAFETY: the reserved backing covers the tail. Zero is a valid u8,
        // and the initialized prefix is left untouched.
        unsafe { self.ptr.as_ptr().add(self.len).write_bytes(0, count) };
        self.len += count;
        Ok(())
    }
}

impl<T> Drop for Buffer<T> {
    fn drop(&mut self) {
        // SAFETY: all len elements are initialized. Slice drop's unwind cleanup
        // destroys remaining elements; then Backing frees storage before fee.
        unsafe { ptr::drop_in_place(ptr::slice_from_raw_parts_mut(self.ptr.as_ptr(), self.len)) };
    }
}

#[cfg(test)]
mod tests;

mod shared;
pub use shared::Shared;

mod account;
/// A prepared zero-copy backing transfer. The buffer remains exclusively
/// borrowed until the preparation is committed or dropped.
pub struct BufferBackingTransfer<'a> {
    account: &'a mut Account,
    destination: Account,
    fee: Option<AllocationLeaseTransfer<'a>>,
}
impl BufferBackingTransfer<'_> {
    /// Installs backing credit and the account used for future growth.
    pub fn commit(self) {
        if let Some(fee) = self.fee {
            fee.commit();
        }
        *self.account = self.destination;
    }
}
pub use account::{Account, AllocationLease, AllocationLeaseTransfer};
