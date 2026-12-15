//! Concrete Ordinary source for actual physical transport allocations.
//! Fixed startup credit is future admission, never evidence of a live graph.
use crate::Error;
#[cfg(target_os = "linux")]
use crate::Shared;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, OrdinaryReservation};
use std::alloc::Layout;
#[cfg(target_os = "linux")]
use std::sync::Mutex;

pub struct Account {
    source: Source,
}
enum Source {
    Parent(MemoryBudget),
    #[cfg(target_os = "linux")]
    Prepaid(Shared<Credit>),
}
#[cfg(target_os = "linux")]
struct Credit {
    available: Mutex<Balance>,
}
#[cfg(target_os = "linux")]
struct Balance {
    free: OrdinaryReservation,
    low: usize,
}
impl Account {
    pub fn from_parent(parent: &MemoryBudget) -> Self {
        Self {
            source: Source::Parent(parent.clone()),
        }
    }
    /// Fixed future credit from the same Ordinary parent, including the exact
    /// shared-control allocation. Supported Linux std mutex metadata is inline.
    /// This is not a new MemoryBudget, a recovery payer or retained graph size.
    #[cfg(target_os = "linux")]
    pub fn prepaid<E>(
        parent: &MemoryBudget,
        total: usize,
        work: impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<Self, Error<E>> {
        let credit = parent
            .reserve_ordinary(total)
            .map_err(|cause| Error::Memory {
                cause,
                class: MemoryClass::Ordinary,
            })?;
        Self::from_ordinary_credit(parent, credit, work)
    }
    /// Exact shared-control allocation included in every prepaid account.
    #[cfg(target_os = "linux")]
    pub fn prepaid_control_bytes() -> usize {
        Shared::<Credit>::allocation_size()
    }

    /// Consumes a class-preserving producer credit. No raw lease can be upgraded.
    /// Physical control metadata and every descendant use this same credit.
    #[cfg(target_os = "linux")]
    pub fn from_ordinary_credit<E>(
        parent: &MemoryBudget,
        mut credit: OrdinaryReservation,
        mut work: impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<Self, Error<E>> {
        work(2, (2 * std::mem::size_of::<Self>()) as u64).map_err(Error::Work)?;
        if !credit.uses_budget(parent) {
            return Err(Error::ForeignPool);
        }
        let metadata = Self::prepaid_control_bytes();
        let total = credit.bytes();
        let amount = total.checked_sub(metadata).ok_or(Error::Capacity {
            requested: metadata,
            available: total,
        })?;
        let available = credit.split(amount).map_err(|_| Error::Capacity {
            requested: amount,
            available: total,
        })?;
        let value = Credit {
            available: Mutex::new(Balance {
                free: available,
                low: amount,
            }),
        };
        let source = Shared::try_new_funded(parent, &mut credit, value, work).map_err(
            |(error, value)| {
                drop(value);
                error
            },
        )?;
        Ok(Self {
            source: Source::Prepaid(source),
        })
    }
    /// Current and minimum available bytes since this prepaid source opened.
    /// Captures overlapping growth and transfer reservations, even if the
    /// subsequent allocation fails. This does not measure allocator overhead.
    /// Direct parents have no fixed prepaid balance.
    // dark: #8602
    #[cfg(target_os = "linux")]
    pub fn prepaid_remaining(&self) -> Option<(usize, usize)> {
        let Source::Prepaid(source) = &self.source else {
            return None;
        };
        let balance = source.available.lock().ok()?;
        Some((balance.free.bytes(), balance.low))
    }

    pub fn try_clone<E>(
        &self,
        mut work: impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<Self, Error<E>> {
        let source = match &self.source {
            Source::Parent(parent) => {
                work(1, (2 * std::mem::size_of::<MemoryBudget>()) as u64).map_err(Error::Work)?;
                Source::Parent(parent.clone())
            }
            #[cfg(target_os = "linux")]
            Source::Prepaid(source) => Source::Prepaid(source.try_clone(work)?),
        };
        Ok(Self { source })
    }
    /// Native factories acquire before allocation and prepay Work. A lease
    /// alone proves neither an element graph nor completed allocation.
    pub fn acquire<E>(
        &self,
        layout: Layout,
        mut work: impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<AllocationLease, Error<E>> {
        // Fixed lease metadata plus its future release/credit-return bookkeeping.
        // This does not pay arbitrary T's destructor or copied payload bytes.
        work(3, (4 * std::mem::size_of::<AllocationLease>()) as u64).map_err(Error::Work)?;
        match &self.source {
            Source::Parent(parent) => {
                let fee =
                    parent
                        .reserve_ordinary(layout.size())
                        .map_err(|cause| Error::Memory {
                            cause,
                            class: MemoryClass::Ordinary,
                        })?;
                Ok(AllocationLease {
                    fee: Some(fee),
                    layout,
                    #[cfg(target_os = "linux")]
                    return_to: None,
                })
            }
            #[cfg(target_os = "linux")]
            Source::Prepaid(source) => {
                let owner = source.try_clone(&mut work)?;
                let mut available = source.available.lock().map_err(|_| Error::Poisoned)?;
                let bytes = available.free.bytes();
                let fee = available
                    .free
                    .split(layout.size())
                    .map_err(|_| Error::Capacity {
                        requested: layout.size(),
                        available: bytes,
                    })?;
                available.low = available.low.min(available.free.bytes());
                Ok(AllocationLease {
                    fee: Some(fee),
                    layout,
                    return_to: Some(owner),
                })
            }
        }
    }
    // The immutable root lease came from the same Ordinary credit as
    // the available balance. No second parent handle or nested lock.
    pub(crate) fn same_parent(&self, other: &Self) -> bool {
        match &self.source {
            Source::Parent(parent) => other.uses_parent(parent),
            #[cfg(target_os = "linux")]
            Source::Prepaid(source) => other.funds(source.root_lease()),
        }
    }
    fn funds(&self, lease: &AllocationLease) -> bool {
        match &self.source {
            Source::Parent(parent) => lease.uses_parent(parent),
            #[cfg(target_os = "linux")]
            Source::Prepaid(source) => source
                .root_lease()
                .fee
                .as_ref()
                .zip(lease.fee.as_ref())
                .is_some_and(|(a, b)| a.same_pool(b)),
        }
    }
    pub fn uses_parent(&self, parent: &MemoryBudget) -> bool {
        match &self.source {
            Source::Parent(actual) => actual.same_pool(parent),
            #[cfg(target_os = "linux")]
            Source::Prepaid(source) => source.root_uses_budget(parent),
        }
    }
}

/// Exact live backing credit; the physical owner drops it AFTER deallocation.
/// Private fields prevent raw-reservation injection or bare graph adoption.
pub struct AllocationLease {
    fee: Option<OrdinaryReservation>,
    layout: Layout,
    #[cfg(target_os = "linux")]
    return_to: Option<Shared<Credit>>,
}
impl AllocationLease {
    pub(super) fn from_ordinary(layout: Layout, fee: OrdinaryReservation) -> Self {
        Self {
            fee: Some(fee),
            layout,
            #[cfg(target_os = "linux")]
            return_to: None,
        }
    }
    /// Prepare the exact replacement funding for this same live allocation.
    ///
    /// The original lease remains charged until commit. A caller can prepare
    /// several physical owners before committing any. Dropping a preparation
    /// refunds the destination and leaves the original payer intact.
    pub fn prepare_transfer<'a, E>(
        &'a mut self,
        destination: &Account,
        work: impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<AllocationLeaseTransfer<'a>, Error<E>> {
        if !destination.funds(self) {
            return Err(Error::ForeignPool);
        }
        let next = destination.acquire(self.layout, work)?;
        Ok(AllocationLeaseTransfer {
            current: self,
            next,
        })
    }
    pub fn layout(&self) -> Layout {
        self.layout
    }
    pub fn uses_parent(&self, parent: &MemoryBudget) -> bool {
        self.fee.as_ref().is_some_and(|fee| fee.uses_budget(parent))
    }
}
/// Destination credit for a live exact allocation. Both sources remain
/// charged until this preparation is either committed or dropped.
pub struct AllocationLeaseTransfer<'a> {
    current: &'a mut AllocationLease,
    next: AllocationLease,
}
impl AllocationLeaseTransfer<'_> {
    /// Switches the existing owner to its admitted payer without moving bytes.
    pub fn commit(self) {
        *self.current = self.next;
    }
}
impl Drop for AllocationLease {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        if let Some(owner) = self.return_to.take() {
            let mut fee = self.fee.take().expect("live allocation credit");
            // No allocation, work callback or user destructor under this lock.
            // Even a poisoned lock must return released financial capacity.
            let mut available = owner
                .available
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            available
                .free
                .merge(&mut fee)
                .expect("same source allocation credit");
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::Buffer;
    use std::convert::Infallible;
    fn work(_: u64, _: u64) -> Result<(), Infallible> {
        Ok(())
    }
    fn capacity(account: &Account) -> usize {
        let Source::Prepaid(source) = &account.source else {
            panic!("prepaid source")
        };
        source.available.lock().unwrap().free.bytes()
    }
    #[test]
    fn prepaid_observation_preserves_metadata_and_root_identity() {
        struct PriorCredit {
            _parent: MemoryBudget,
            _available: Mutex<OrdinaryReservation>,
        }
        assert_eq!(
            Account::prepaid_control_bytes(),
            Shared::<PriorCredit>::allocation_size()
        );
        let pool = MemoryBudget::new(4096, 0).unwrap();
        let foreign = MemoryBudget::new(4096, 0).unwrap();
        let prepaid = Account::prepaid(&pool, 1024, work).unwrap();
        let other = Account::prepaid(&foreign, 1024, work).unwrap();
        let direct = Account::from_parent(&pool);
        assert!(direct.same_parent(&prepaid) && prepaid.same_parent(&direct));
        assert!(!prepaid.same_parent(&other));
        let before = other.prepaid_remaining();
        let mut lease = prepaid.acquire(Layout::new::<u64>(), work).unwrap();
        assert!(matches!(
            lease.prepare_transfer(&other, work),
            Err(Error::ForeignPool)
        ));
        assert_eq!(other.prepaid_remaining(), before);
        lease.prepare_transfer(&direct, work).unwrap().commit();
        assert!(lease.uses_parent(&pool));
    }
    #[test]
    fn prepaid_startup_refuses_total_minus_one_and_refunds_all_partial_credit() {
        let total = 24 * 1024;
        let pool = MemoryBudget::new(total - 1, 0).unwrap();
        assert!(matches!(
            Account::prepaid(&pool, total, work),
            Err(Error::Memory {
                class: MemoryClass::Ordinary,
                ..
            })
        ));
        assert_eq!(pool.used(), 0);
    }
    #[test]
    fn released_real_backing_replenishes_future_credit_without_a_second_parent_charge() {
        let total = 24 * 1024;
        let pool = MemoryBudget::new(total, 0).unwrap();
        let foreign = MemoryBudget::new(total, 0).unwrap();
        let account = Account::prepaid(&pool, total, work).unwrap();
        let cap = capacity(&account);
        assert!(cap < total);
        assert_eq!(account.prepaid_remaining(), Some((cap, cap)));
        assert_eq!(Account::from_parent(&pool).prepaid_remaining(), None);
        assert_eq!(pool.used(), total);
        let mut first = Buffer::from_account(account.try_clone(work).unwrap());
        first
            .try_extend_from_slice(&vec![17u8; cap / 2], work)
            .unwrap();
        assert!(first.backing_uses_budget(&pool));
        assert!(!first.backing_uses_budget(&foreign));
        assert_eq!(
            first.try_reserve_exact(cap - first.len(), work),
            Err(Error::Capacity {
                requested: cap,
                available: cap - cap / 2
            })
        );
        assert!(first.as_slice().iter().all(|byte| *byte == 17));
        assert_eq!(pool.used(), total);
        drop(first);
        assert_eq!(capacity(&account), cap);
        assert_eq!(account.prepaid_remaining(), Some((cap, cap - cap / 2)));
        // The reservation is still explicitly future credit; the physical
        // released buffer no longer owns it and a new full backing can use it.
        let mut second = Buffer::<u8>::from_account(account.try_clone(work).unwrap());
        second.try_reserve_exact(cap, work).unwrap();
        assert_eq!(capacity(&account), 0);
        drop(second);
        assert_eq!(account.prepaid_remaining(), Some((cap, 0)));
        assert_eq!(capacity(&account), cap);
        drop(account);
        assert_eq!(pool.used(), 0);
    }
    #[test]
    fn buffer_retains_the_actual_slot_credit_owner_after_source_handle_drop() {
        let total = 24 * 1024;
        let pool = MemoryBudget::new(total, 0).unwrap();
        let account = Account::prepaid(&pool, total, work).unwrap();
        let mut buffer = Buffer::<u8>::from_account(account.try_clone(work).unwrap());
        buffer
            .try_extend_from_slice(b"complete owned backing", work)
            .unwrap();
        drop(account);
        assert_eq!(pool.used(), total);
        assert_eq!(buffer.as_slice(), b"complete owned backing");
        drop(buffer);
        assert_eq!(pool.used(), 0);
    }
    #[test]
    fn actual_backing_handoff_replenishes_header_source_and_retains_io_source() {
        let slot = 24 * 1024;
        let pool = MemoryBudget::new(2 * slot, 0).unwrap();
        let header = Account::prepaid(&pool, slot, work).unwrap();
        let io = Account::prepaid(&pool, slot, work).unwrap();
        let header_capacity = capacity(&header);
        let io_capacity = capacity(&io);
        let mut buffer = Buffer::<u8>::from_account(header.try_clone(work).unwrap());
        buffer
            .try_extend_from_slice(b"live authenticated bytes", work)
            .unwrap();
        let pointer = buffer.as_slice().as_ptr();
        let bytes = buffer.capacity();
        assert_eq!(capacity(&header), header_capacity - bytes);
        buffer
            .try_move_backing_to(io.try_clone(work).unwrap(), work)
            .unwrap_or_else(|_| panic!("same-parent destination has exact capacity"));
        assert_eq!(buffer.as_slice().as_ptr(), pointer);
        assert_eq!(capacity(&header), header_capacity);
        assert_eq!(capacity(&io), io_capacity - bytes);
        drop(header);
        assert_eq!(pool.used(), slot);
        drop(io);
        // The real buffer's Account and AllocationLease both keep IO credit
        // alive; dropping external handles cannot release the flow early.
        assert_eq!(pool.used(), slot);
        assert_eq!(buffer.as_slice(), b"live authenticated bytes");
        drop(buffer);
        assert_eq!(pool.used(), 0);
    }
    #[test]
    fn staged_owner_transfers_refund_both_sources_on_cancel_and_move_together() {
        let metadata = Account::prepaid_control_bytes();
        let slot = 24 * 1024;
        let pool = MemoryBudget::new(3 * slot, 0).unwrap();
        let header = Account::prepaid(&pool, slot, work).unwrap();
        let source_capacity = capacity(&header);
        let layout = Layout::new::<[u8; 40]>();
        let mut native_lease = header.acquire(layout, work).unwrap();
        let actual = Box::new([0_u8; 40]);
        let native_pointer = actual.as_ptr();
        let mut buffer = Buffer::from_account(header.try_clone(work).unwrap());
        buffer
            .try_extend_from_slice(b"authenticated", work)
            .unwrap();
        let record_pointer = buffer.as_slice().as_ptr();
        let bytes = buffer.capacity();
        let total = bytes + layout.size();
        let short = Account::prepaid(&pool, metadata + total - 1, work).unwrap();

        let paused = native_lease.prepare_transfer(&short, work).unwrap();
        assert!(matches!(
            buffer.prepare_backing_transfer(short.try_clone(work).unwrap(), work),
            Err((Error::Capacity { .. }, _))
        ));
        drop(paused);
        assert_eq!(capacity(&short), total - 1);
        assert_eq!(capacity(&header), source_capacity - total);
        assert_eq!(buffer.as_slice().as_ptr(), record_pointer);

        let exact = Account::prepaid(&pool, metadata + total, work).unwrap();
        let native = native_lease.prepare_transfer(&exact, work).unwrap();
        let record = buffer
            .prepare_backing_transfer(exact.try_clone(work).unwrap(), work)
            .unwrap_or_else(|_| panic!("exact room for all physical owners"));
        assert_eq!(capacity(&header), source_capacity - total);
        assert_eq!(capacity(&exact), 0);
        native.commit();
        record.commit();
        assert_eq!(capacity(&header), source_capacity);
        assert_eq!(capacity(&exact), 0);
        assert_eq!(buffer.as_slice().as_ptr(), record_pointer);
        assert_eq!(actual.as_ptr(), native_pointer);
        drop(actual);
        drop(buffer);
        assert_eq!(capacity(&exact), bytes);
        drop(native_lease);
        assert_eq!(capacity(&exact), total);
    }
    #[test]
    fn exhausted_work_cannot_split_credit_or_allocate_into_spare_source_capacity() {
        let total = 24 * 1024;
        let pool = MemoryBudget::new(total, 0).unwrap();
        let account = Account::prepaid(&pool, total, work).unwrap();
        let original = capacity(&account);
        let mut buffer = Buffer::<u8>::from_account(account.try_clone(work).unwrap());
        assert_eq!(
            buffer.try_reserve_exact(1024, |_, _| Err("cancelled")),
            Err(Error::Work("cancelled"))
        );
        assert_eq!(buffer.capacity(), 0);
        assert_eq!(capacity(&account), original);
        drop(buffer);
        drop(account);
        assert_eq!(pool.used(), 0);
    }
}
