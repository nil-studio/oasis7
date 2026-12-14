//! Eight startup-paid Native headers from the existing transport pool.
use super::{HEADER_CHARGE, Result};
use crate::orthogonal_blob::BlobProvider;
use oasis7_proto::memory_budget::OrdinaryReservation;
#[cfg(target_os = "linux")]
use oasis7_transport_storage::{Account, Buffer};
use std::{
    marker::PhantomData,
    ops::{Deref, DerefMut},
    sync::atomic::{AtomicUsize, Ordering},
};

pub(super) const SLOTS: usize = 8;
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

    // Each slot includes its inline handle and the prepaid control block.
    // Reading after all owners drop still captures short-lived overlap.
    #[cfg(all(test, debug_assertions, target_os = "linux"))]
    pub(super) fn returned_peaks(&self) -> [usize; SLOTS] {
        assert_eq!(self.active(), 0);
        let capacity = Self::prepaid_slot_bytes() - Account::prepaid_control_bytes();
        std::array::from_fn(|index| {
            let (now, low) = self.physical[index].prepaid_remaining().unwrap();
            assert_eq!(now, capacity, "header backing still held in slot {index}");
            let peak = capacity.checked_sub(low).unwrap();
            Self::INLINE_BYTES.div_ceil(SLOTS) + Account::prepaid_control_bytes() + peak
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
        Ok(Admission {
            pool: self,
            bit,
            #[cfg(target_os = "linux")]
            phase: std::sync::OnceLock::new(),
        })
    }

    #[cfg(test)]
    pub(super) fn active(&self) -> usize {
        self.occupied.load(Ordering::Acquire).count_ones() as usize
    }
}

pub(crate) struct Admission<'a> {
    pool: &'a HeaderPool,
    bit: usize,
    // Unset during startup, Some(account) during I/O, then permanently closed.
    #[cfg(target_os = "linux")]
    phase: std::sync::OnceLock<std::sync::Mutex<Option<Account>>>,
}

impl<'pool> Admission<'pool> {
    #[cfg(target_os = "linux")]
    pub(super) fn startup_account(&self) -> Option<&Account> {
        if self.phase.get().is_some() {
            return None;
        }
        Some(&self.pool.physical[self.bit.trailing_zeros() as usize])
    }

    #[cfg(target_os = "linux")]
    pub(super) fn release_header(&self, account: Account) -> std::io::Result<()> {
        self.phase
            .set(std::sync::Mutex::new(Some(account)))
            .map_err(|_| std::io::ErrorKind::InvalidInput)?;
        self.pool.occupied.fetch_and(!self.bit, Ordering::AcqRel);
        Ok(())
    }

    #[cfg(target_os = "linux")]
    pub(super) fn finish_phase(&self) {
        if let Some(phase) = self.phase.get() {
            drop(phase.lock().unwrap_or_else(|e| e.into_inner()).take());
        }
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn test_buffer_capacity(&self) -> usize {
        HeaderPool::prepaid_slot_bytes() - Account::prepaid_control_bytes()
    }

    pub(crate) fn buffer(&self, capacity: usize) -> Result<HeaderBytes<'_>> {
        Ok(HeaderBytes {
            backing: self.reserve_backing(capacity)?,
            _admission: PhantomData,
        })
    }

    // HPACK tables have their own startup-paid Ordinary account. Keep the
    // header admission live as well, so a table cannot outlive its slot.
    #[cfg(target_os = "linux")]
    pub(super) fn hpack_table_buffer(&self, tables: &Account) -> Result<HeaderBytes<'_>> {
        let capacity = bounded_h2::unbuffered::HPACK_DYNAMIC_TABLE_BYTES;
        let work = |_, _| Ok::<(), std::convert::Infallible>(());
        let mut backing = Buffer::from_account(tables.try_clone(work).map_err(|_| 503_u16)?);
        backing
            .try_reserve_exact(capacity, work)
            .map_err(|_| 503_u16)?;
        Ok(HeaderBytes {
            backing,
            _admission: PhantomData,
        })
    }

    pub(super) fn owned_zeroed_buffer(self, capacity: usize) -> Result<OwnedHeaderBytes<'pool>> {
        let mut backing = self.reserve_backing(capacity)?;
        extend_backing(&mut backing, capacity)?;
        Ok(OwnedHeaderBytes {
            backing,
            _admission: self,
        })
    }

    fn reserve_backing(&self, capacity: usize) -> Result<HeaderBacking> {
        #[cfg(target_os = "linux")]
        let backing = {
            let work = |_, _| Ok::<(), std::convert::Infallible>(());
            let account = match self.startup_account() {
                Some(header) => header.try_clone(work),
                None => self
                    .phase
                    .get()
                    .ok_or(503_u16)?
                    .lock()
                    .map_err(|_| 503_u16)?
                    .as_ref()
                    .ok_or(503_u16)?
                    .try_clone(work),
            }
            .map_err(|_| 503_u16)?;
            let mut bytes = Buffer::from_account(account);
            bytes
                .try_reserve_exact(capacity, work)
                .map_err(|_| 503_u16)?;
            bytes
        };
        #[cfg(not(target_os = "linux"))]
        let backing = Vec::with_capacity(capacity);
        Ok(backing)
    }
}

#[cfg(target_os = "linux")]
impl<'storage> bounded_h2::unbuffered::HpackTableBackingTransfer<'storage, &Account>
    for HeaderBytes<'_>
{
    type Prepared = oasis7_transport_storage::BufferBackingTransfer<'storage>;
    type Error = std::io::Error;
    fn prepare_transfer(
        &'storage mut self,
        destination: &Account,
    ) -> std::io::Result<Self::Prepared> {
        let work = |_, _| Ok::<(), std::convert::Infallible>(());
        let next = destination
            .try_clone(work)
            .map_err(|_| std::io::ErrorKind::OutOfMemory)?;
        self.backing
            .prepare_backing_transfer(next, work)
            .map_err(|_| std::io::ErrorKind::OutOfMemory.into())
    }
}

impl Drop for Admission<'_> {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        if self.phase.get().is_some() {
            return;
        }
        self.pool.occupied.fetch_and(!self.bit, Ordering::AcqRel);
    }
}

#[cfg(target_os = "linux")]
type HeaderBacking = Buffer<u8>;
#[cfg(not(target_os = "linux"))]
type HeaderBacking = Vec<u8>;

pub(super) struct OwnedHeaderBytes<'pool> {
    // Backing is physically returned before the slot becomes available.
    backing: HeaderBacking,
    _admission: Admission<'pool>,
}

impl AsRef<[u8]> for OwnedHeaderBytes<'_> {
    fn as_ref(&self) -> &[u8] {
        self.backing.as_slice()
    }
}

impl Deref for OwnedHeaderBytes<'_> {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        self.as_ref()
    }
}

impl DerefMut for OwnedHeaderBytes<'_> {
    fn deref_mut(&mut self) -> &mut [u8] {
        self.backing.as_mut_slice()
    }
}

pub(crate) struct HeaderBytes<'slot> {
    _admission: PhantomData<&'slot ()>,
    backing: HeaderBacking,
}

fn extend_backing(backing: &mut HeaderBacking, length: usize) -> Result<()> {
    #[cfg(target_os = "linux")]
    backing
        .try_extend_zeroed(length, |_, _| Ok::<(), std::convert::Infallible>(()))
        .map_err(|_| 503_u16)?;
    #[cfg(not(target_os = "linux"))]
    backing.resize(backing.len() + length, 0);
    Ok(())
}

impl HeaderBytes<'_> {
    pub(crate) fn extend_zeroed(&mut self, length: usize) -> Result<()> {
        extend_backing(&mut self.backing, length)
    }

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

// Keep the admission borrow live until the backing is destroyed, including
// when the caller no longer reads or writes the bytes.
impl Drop for HeaderBytes<'_> {
    fn drop(&mut self) {}
}

impl DerefMut for HeaderBytes<'_> {
    fn deref_mut(&mut self) -> &mut [u8] {
        self.backing.as_mut_slice()
    }
}

impl AsRef<[u8]> for HeaderBytes<'_> {
    fn as_ref(&self) -> &[u8] {
        self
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
    use crate::orthogonal_blob_read_http::{
        AuthorityPayloads, CorsHeaders, StagedHead, head_hex::HexPayload,
        header_framing::HeaderProgress, read_head,
    };
    use oasis7_proto::memory_budget::MemoryBudget;
    use std::io::{Cursor, Write};

    fn authority_head(signed: usize, certificate: usize) -> Vec<u8> {
        format!(
            "GET /v1/blobs/{} HTTP/1.1\r\nHost: localhost\r\nX-Oasis7-Signed-Request: {}\r\nX-Oasis7-Session-Certificate: {}\r\n\r\n",
            "12".repeat(32),
            "ab".repeat(signed),
            "cd".repeat(certificate),
        )
        .into_bytes()
    }

    #[test]
    fn native_header_pays_only_decoded_authorities_in_its_occupied_slot() {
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
        let admission = pool.admit().unwrap();
        let room = admission.test_buffer_capacity();
        let other = pool.admit().unwrap();
        assert_eq!(pool.active(), 2);
        // Retain a whole-record-sized paid stand-in to expose any lingering
        // 16 KiB raw HTTP allocation. The plaintext reader borrows its slot.
        let record_bytes = (1 << 14) + 256 + 5;
        let retained_record = admission.buffer(record_bytes).unwrap();
        let body = b"after the header";
        let origins = [format!("https://{}", "x".repeat(504))];
        for (signed, certificate) in [(1, 1), (4096, 256)] {
            let head = authority_head(signed, certificate);
            let input_bytes = [
                &head[..head.len() - 2],
                b"Origin: ",
                origins[0].as_bytes(),
                b"\r\n\r\n",
                body,
            ]
            .concat();
            let mut input = Cursor::new(input_bytes);
            let mut cors = CorsHeaders::default();
            let (_, payloads) = read_head(&mut input, &origins, &admission, false)
                .unwrap()
                .parse(&mut cors)
                .unwrap();
            assert_eq!(cors.0.unwrap().as_ptr(), origins[0].as_ptr());
            let mut output = [0; 600];
            let mut rendered = Cursor::new(output.as_mut_slice());
            write!(rendered, "{cors}").unwrap();
            let expected = format!(
                "Access-Control-Allow-Origin: {}\r\nVary: Origin\r\n",
                origins[0]
            );
            assert_eq!(
                &rendered.get_ref()[..rendered.position() as usize],
                expected.as_bytes()
            );
            let request = payloads.signed_request.unwrap().unwrap();
            let delegation = payloads.certificate.unwrap().unwrap();
            assert_eq!(request.len(), signed);
            assert!(request.iter().all(|&byte| byte == 0xab));
            assert_eq!(delegation.len(), certificate);
            assert!(delegation.iter().all(|&byte| byte == 0xcd));
            assert_eq!(&input.get_ref()[input.position() as usize..], body);
            let available = room - record_bytes - signed - certificate;
            assert!(admission.buffer(available + 1).is_err());
            assert!(admission.buffer(available).is_ok());
            assert!(other.buffer(room).is_ok());
            drop(request);
            drop(delegation);
            assert!(admission.buffer(room - record_bytes).is_ok());
        }

        let mut chunk = authority_head(48, 1);
        let header_len = chunk.len();
        chunk.extend_from_slice(body);
        let split = header_len - 3;
        let mut staged = StagedHead::new(&[], false, &admission);
        assert_eq!(
            staged.feed(&chunk[..split]),
            (split, HeaderProgress::Incomplete)
        );
        assert_eq!(
            staged.feed(&chunk[split..]),
            (header_len - split, HeaderProgress::Complete)
        );
        assert_eq!(&chunk[header_len..], body);
        let (
            _,
            AuthorityPayloads {
                signed_request,
                certificate,
            },
        ) = staged.parse(&mut CorsHeaders::default()).unwrap();
        assert_eq!(signed_request.unwrap().unwrap().len(), 48);
        assert_eq!(certificate.unwrap().unwrap().len(), 1);
        assert!(admission.buffer(room - record_bytes).is_ok());

        drop(retained_record);

        let mut promoted = HexPayload::new(64);
        for _ in 0..128 {
            promoted.feed(b'a', &admission);
        }
        let backing = promoted.paid_address().unwrap();
        let output = promoted.finish(&admission).unwrap();
        assert_eq!(output.as_ptr(), backing);
        drop(output);

        let limited = admission.buffer(room - 1).unwrap();
        for (size, expected) in [(32, 503), (4097, 413)] {
            let (_, payloads) = read_head(
                &mut authority_head(size, 1).as_slice(),
                &[],
                &admission,
                false,
            )
            .unwrap()
            .parse(&mut CorsHeaders::default())
            .unwrap();
            assert_eq!(payloads.signed_request.unwrap().err(), Some(expected));
        }
        drop(limited);
        let mut invalid = authority_head(4096, 256);
        invalid.truncate(invalid.len() - 2);
        invalid.extend_from_slice(b"X-Bad: \xff\r\n\r\n");
        assert_eq!(
            read_head(&mut invalid.as_slice(), &[], &admission, false).err(),
            Some(400)
        );
        assert!(admission.buffer(room).is_ok());
        let occupied = admission.bit;
        let mut metadata = admission.owned_zeroed_buffer(room).unwrap();
        assert_eq!(metadata.len(), room);
        assert!(metadata.iter().all(|&byte| byte == 0));
        metadata[room - 1] = 0x7f;
        assert_eq!(pool.active(), 2);
        assert_eq!(metadata[room - 1], 0x7f);
        drop(metadata);
        assert_eq!(pool.active(), 1);
        let reclaimed = pool.admit().unwrap();
        assert_eq!(reclaimed.bit, occupied);
        assert!(reclaimed.buffer(room).is_ok());
        assert!(reclaimed.owned_zeroed_buffer(room + 1).is_err());
        assert_eq!(pool.active(), 1);
        drop(other);
        assert_eq!(pool.active(), 0);
        drop(pool);
        drop(credit);
        assert_eq!(parent.used(), 0);
    }
}
