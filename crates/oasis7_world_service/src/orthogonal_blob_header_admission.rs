//! Eight startup-paid Native headers from the existing transport pool.
use super::{HEADER_CHARGE, Result};
use crate::orthogonal_blob::BlobProvider;
use oasis7_proto::memory_budget::OrdinaryReservation;
#[cfg(target_os = "linux")]
use oasis7_transport_storage::{Account, Buffer};
use std::{
    marker::PhantomData,
    ops::Deref,
    sync::atomic::{AtomicUsize, Ordering},
};

const SLOTS: usize = 8;
const VALID_SLOTS: usize = (1 << SLOTS) - 1;

pub(super) struct HeaderPool {
    occupied: AtomicUsize,
    #[cfg(target_os = "linux")]
    physical: [Account; SLOTS],
}

impl HeaderPool {
    // One inline Account handle belongs to each startup slot. Its credit
    // remains in the owner while its shared arena uses the rest of that slot.
    pub(super) const INLINE_BYTES: usize =
        std::mem::size_of::<Self>() - std::mem::size_of::<AtomicUsize>();

    #[cfg(target_os = "linux")]
    fn prepaid_slot_bytes() -> usize {
        HEADER_CHARGE - Self::INLINE_BYTES.div_ceil(SLOTS)
    }

    pub(super) fn new(
        provider: &BlobProvider,
        credit: &mut OrdinaryReservation,
    ) -> std::result::Result<Self, &'static str> {
        #[cfg(target_os = "linux")]
        let physical = {
            let mut accounts = std::array::from_fn::<_, SLOTS, _>(|_| None);
            for account in &mut accounts {
                let slot = credit
                    .split(Self::prepaid_slot_bytes())
                    .map_err(|_| "HTTP header credit")?;
                *account = Some(
                    provider
                        .transport_account(slot)
                        .map_err(|_| "HTTP header account")?,
                );
            }
            accounts.map(|account| account.expect("all HTTP accounts installed"))
        };
        #[cfg(not(target_os = "linux"))]
        let _ = (provider, credit, HEADER_CHARGE);
        Ok(Self {
            occupied: AtomicUsize::new(0),
            #[cfg(target_os = "linux")]
            physical,
        })
    }

    pub(super) fn admit(&self) -> Result<Admission<'_>> {
        let previous = self
            .occupied
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |mask| {
                let free = !mask & VALID_SLOTS;
                (free != 0).then(|| mask | (1 << free.trailing_zeros()))
            })
            .map_err(|_| 429_u16)?;
        let bit = 1 << (!previous & VALID_SLOTS).trailing_zeros();
        Ok(Admission { pool: self, bit })
    }

    #[cfg(test)]
    pub(super) fn active(&self) -> usize {
        self.occupied.load(Ordering::Acquire).count_ones() as usize
    }
}

pub(crate) struct Admission<'a> {
    pool: &'a HeaderPool,
    bit: usize,
}

impl Admission<'_> {
    pub(super) fn buffer(&self, capacity: usize) -> Result<HeaderBytes<'_>> {
        #[cfg(target_os = "linux")]
        let backing = {
            let account = &self.pool.physical[self.bit.trailing_zeros() as usize];
            let work = |_, _| Ok::<(), std::convert::Infallible>(());
            let mut bytes = Buffer::from_account(account.try_clone(work).map_err(|_| 503_u16)?);
            bytes
                .try_reserve_exact(capacity, work)
                .map_err(|_| 503_u16)?;
            bytes
        };
        #[cfg(not(target_os = "linux"))]
        let backing = Vec::with_capacity(capacity);
        Ok(HeaderBytes {
            backing,
            _admission: PhantomData,
        })
    }
}

impl Drop for Admission<'_> {
    fn drop(&mut self) {
        self.pool.occupied.fetch_and(!self.bit, Ordering::AcqRel);
    }
}

pub(super) struct HeaderBytes<'slot> {
    _admission: PhantomData<&'slot ()>,
    #[cfg(target_os = "linux")]
    backing: Buffer<u8>,
    #[cfg(not(target_os = "linux"))]
    backing: Vec<u8>,
}

impl HeaderBytes<'_> {
    pub(super) fn push(&mut self, byte: u8) -> Result<()> {
        #[cfg(target_os = "linux")]
        self.backing
            .try_push(byte, |_, _| Ok::<(), std::convert::Infallible>(()))
            .map_err(|_| 503_u16)?;
        #[cfg(not(target_os = "linux"))]
        self.backing.push(byte);
        Ok(())
    }
}

impl Deref for HeaderBytes<'_> {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        self.backing.as_slice()
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::orthogonal_blob_read_http::{HEADER_LIMIT, read_head};
    use oasis7_proto::memory_budget::MemoryBudget;
    use std::io::Cursor;

    #[test]
    fn native_header_wire_uses_and_refunds_only_its_occupied_slot() {
        let parent = MemoryBudget::new(SLOTS * HEADER_CHARGE, 0).unwrap();
        let mut credit = parent.reserve_ordinary(SLOTS * HEADER_CHARGE).unwrap();
        let bytes = HeaderPool::prepaid_slot_bytes();
        let pool = HeaderPool {
            occupied: AtomicUsize::new(0),
            physical: std::array::from_fn(|_| {
                Account::from_ordinary_credit(&parent, credit.split(bytes).unwrap(), |_, _| {
                    Ok::<(), std::convert::Infallible>(())
                })
                .unwrap()
            }),
        };
        assert_eq!(credit.bytes(), HeaderPool::INLINE_BYTES);
        let room = bytes - Account::prepaid_control_bytes();
        let admission = pool.admit().unwrap();
        let other = pool.admit().unwrap();
        assert_eq!(pool.active(), 2);
        let head = b"OPTIONS /v1/blobs HTTP/1.1\r\nHost: localhost\r\n\r\n";
        let body = b"after the header";
        let mut input = Cursor::new([head.as_slice(), body.as_slice()].concat());
        let wire = read_head(&mut input, &[], &admission).unwrap();
        assert!(admission.buffer(room - HEADER_LIMIT + 1).is_err());
        assert!(admission.buffer(room - HEADER_LIMIT).is_ok());
        assert!(other.buffer(room).is_ok());
        assert_eq!(&input.get_ref()[input.position() as usize..], body);
        drop(wire);
        assert!(admission.buffer(room).is_ok());

        let invalid = b"GET / HTTP/1.1\r\nX-Bad: \xff\r\n\r\n";
        assert_eq!(
            read_head(&mut invalid.as_slice(), &[], &admission).err(),
            Some(400)
        );
        assert!(admission.buffer(room).is_ok());
        drop(admission);
        drop(other);
        assert_eq!(pool.active(), 0);
        drop(pool);
        drop(credit);
        assert_eq!(parent.used(), 0);
    }
}
