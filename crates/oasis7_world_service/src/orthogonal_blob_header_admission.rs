//! Actual eight startup-credit owners; no per-connection budget is created.
#[cfg(target_os = "linux")]
use super::HEADER_CHARGE;
use super::Result;
use crate::orthogonal_blob::BlobProvider;
use oasis7_proto::memory_budget::OrdinaryReservation;
#[cfg(target_os = "linux")]
use oasis7_transport_storage::{Account, Buffer};
use std::{
    io,
    ops::{Deref, DerefMut},
    sync::atomic::{AtomicUsize, Ordering},
};

const SLOTS: usize = 8;
const ALL: usize = (1 << SLOTS) - 1;
pub(super) struct HeaderPool {
    occupied: AtomicUsize,
    #[cfg(target_os = "linux")]
    accounts: [Account; SLOTS],
}
impl HeaderPool {
    pub(super) fn new(
        provider: &BlobProvider,
        credit: &mut OrdinaryReservation,
    ) -> std::result::Result<Self, &'static str> {
        #[cfg(target_os = "linux")]
        let accounts = {
            let mut accounts = std::array::from_fn::<_, SLOTS, _>(|_| None);
            for slot in &mut accounts {
                let source = credit
                    .split(HEADER_CHARGE)
                    .map_err(|_| "HTTP header credit")?;
                *slot = Some(
                    provider
                        .transport_account(source, |_, _| Ok::<(), std::convert::Infallible>(()))
                        .map_err(|_| "HTTP header account")?,
                );
            }
            accounts.map(|value| value.expect("eight initialized header sources"))
        };
        #[cfg(not(target_os = "linux"))]
        let _ = (provider, credit);
        Ok(Self {
            occupied: AtomicUsize::new(0),
            #[cfg(target_os = "linux")]
            accounts,
        })
    }
    pub(super) fn admit(&self) -> Result<Admission<'_>> {
        let previous = self
            .occupied
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |mask| {
                let free = (!mask) & ALL;
                (free != 0).then(|| mask | (1 << free.trailing_zeros()))
            })
            .map_err(|_| 429_u16)?;
        let bit = 1 << (((!previous) & ALL).trailing_zeros());
        Ok(Admission { pool: self, bit })
    }
    pub(super) fn owns(&self, admission: &Admission<'_>) -> bool {
        std::ptr::eq(self, admission.pool)
    }
    #[cfg(test)]
    pub(super) fn active(&self) -> usize {
        self.occupied.load(Ordering::Acquire).count_ones() as usize
    }
}
/// A real occupied slot in this HTTP owner's fixed pool. Fields are private;
/// neither a caller bit nor an arbitrary reservation can manufacture one.
pub(crate) struct Admission<'a> {
    pool: &'a HeaderPool,
    bit: usize,
}
impl Drop for Admission<'_> {
    fn drop(&mut self) {
        self.pool.occupied.fetch_and(!self.bit, Ordering::AcqRel);
    }
}
impl Admission<'_> {
    pub(super) fn bytes(
        &self,
        capacity: usize,
        mut work: impl FnMut(u64, u64) -> io::Result<()>,
    ) -> std::result::Result<HeaderBytes, oasis7_transport_storage::Error<io::Error>> {
        #[cfg(target_os = "linux")]
        {
            let account =
                self.pool.accounts[self.bit.trailing_zeros() as usize].try_clone(&mut work)?;
            let mut buffer = Buffer::from_account(account);
            buffer.try_reserve_exact(capacity, work)?;
            Ok(HeaderBytes::Physical(buffer))
        }
        #[cfg(not(target_os = "linux"))]
        {
            // Preserve the old Native path. Darwin std Mutex storage is not
            // qualified by the Linux inline-control profile.
            work(1, capacity as u64).map_err(oasis7_transport_storage::Error::Work)?;
            Ok(HeaderBytes::Legacy(Vec::with_capacity(capacity)))
        }
    }
}
pub(crate) enum HeaderBytes {
    #[cfg(target_os = "linux")]
    Physical(Buffer<u8>),
    #[cfg(not(target_os = "linux"))]
    Legacy(Vec<u8>),
}
impl Deref for HeaderBytes {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            #[cfg(target_os = "linux")]
            Self::Physical(buffer) => buffer.as_slice(),
            #[cfg(not(target_os = "linux"))]
            Self::Legacy(buffer) => buffer,
        }
    }
}
impl DerefMut for HeaderBytes {
    fn deref_mut(&mut self) -> &mut [u8] {
        match self {
            #[cfg(target_os = "linux")]
            Self::Physical(buffer) => buffer.as_mut_slice(),
            #[cfg(not(target_os = "linux"))]
            Self::Legacy(buffer) => buffer,
        }
    }
}
impl HeaderBytes {
    pub(super) fn extend_zeroed(
        &mut self,
        count: usize,
        work: impl FnMut(u64, u64) -> io::Result<()>,
    ) -> std::result::Result<(), oasis7_transport_storage::Error<io::Error>> {
        match self {
            #[cfg(target_os = "linux")]
            Self::Physical(buffer) => buffer.try_extend_zeroed(count, work),
            #[cfg(not(target_os = "linux"))]
            Self::Legacy(buffer) => {
                use oasis7_transport_storage::Error;

                let mut work = work;
                let length = buffer.len().checked_add(count).ok_or(Error::Layout)?;
                if length > buffer.capacity() {
                    return Err(Error::Layout);
                }
                work(1, count as u64).map_err(Error::Work)?;
                buffer.resize(length, 0);
                Ok(())
            }
        }
    }

    pub(super) fn push(
        &mut self,
        byte: u8,
        work: impl FnMut(u64, u64) -> io::Result<()>,
    ) -> std::result::Result<(), oasis7_transport_storage::Error<io::Error>> {
        match self {
            #[cfg(target_os = "linux")]
            Self::Physical(buffer) => buffer.try_push(byte, work).map_err(|(error, _)| error),
            #[cfg(not(target_os = "linux"))]
            Self::Legacy(buffer) => {
                let mut work = work;
                work(1, 1).map_err(oasis7_transport_storage::Error::Work)?;
                buffer.push(byte);
                Ok(())
            }
        }
    }
}
