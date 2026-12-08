//! One owned output credit: returning the buffer never releases its phase early.
use super::*;
use std::{
    io,
    sync::{Condvar, Weak},
    time::{Duration, Instant},
};
const OUTPUT_BYTES: usize = 16 * 1024;
// Includes both Arc headers, phase/retainer, slot, chunk/Bytes owner control,
// hash/path bookkeeping. Payload and native decoder remain in the same 512KiB.
const CONTROL_BYTES: usize = 4096;
// bytes 1.x Owned<T> adds an AtomicUsize to T; allow alignment/Arc headers as
// well as both in-flight chunk and slot control. This excludes allocator/RSS,
// native C, network and thread-stack qualification.
const _: () = assert!(
    CONTROL_BYTES
        >= std::mem::size_of::<OutputSlot>()
            + 2 * std::mem::size_of::<OwnedVerifiedChunk>()
            + 8 * std::mem::size_of::<usize>()
);
pub(super) struct Buffer {
    pub(super) bytes: Box<[u8; OUTPUT_BYTES]>,
    _charge: MemoryReservation,
}
pub(super) struct OutputSlot {
    buffer: Mutex<Option<Buffer>>,
    ready: Condvar,
}
impl OutputSlot {
    pub(super) fn new(workspace: &mut OrdinaryReservation) -> Result<Arc<Self>> {
        let charge = workspace
            .split(OUTPUT_BYTES + CONTROL_BYTES)
            .map_err(|_| Error::Invalid)?
            .downgrade();
        Ok(Arc::new(Self {
            buffer: Mutex::new(Some(Buffer {
                bytes: Box::new([0; OUTPUT_BYTES]),
                _charge: charge,
            })),
            ready: Condvar::new(),
        }))
    }
    pub(super) fn take(
        &self,
        deadline: Option<Instant>,
        cancelled: &impl Fn() -> bool,
    ) -> io::Result<Buffer> {
        loop {
            check(deadline, cancelled)?;
            let mut slot = self
                .buffer
                .lock()
                .map_err(|_| io::Error::other("output credit poisoned"))?;
            if let Some(buffer) = slot.take() {
                return Ok(buffer);
            }
            let wait = deadline.map_or(Duration::from_millis(10), |d| {
                d.saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(10))
            });
            // No caller code/cancel hook is invoked under this mutex.
            drop(
                self.ready
                    .wait_timeout(slot, wait)
                    .map_err(|_| io::Error::other("output credit poisoned"))?,
            );
        }
    }
}
pub(super) fn check(deadline: Option<Instant>, cancelled: &impl Fn() -> bool) -> io::Result<()> {
    if cancelled() {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "asset stream cancelled",
        ));
    }
    if deadline.is_some_and(|d| Instant::now() >= d) {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "asset stream deadline",
        ));
    }
    Ok(())
}
/// Immutable provisional output. May be moved directly into `Bytes::from_owner`.
/// It carries the real lease/owner/phase charge even after the decoder exits.
/// It is not a verified EOF receipt or an authorization grant.
/// ```compile_fail
/// use oasis7_cas::verified_retention::OwnedVerifiedChunk;
/// fn detach(mut chunk: OwnedVerifiedChunk) { chunk.as_mut()[0] = 0; }
/// ```
pub struct OwnedVerifiedChunk {
    buffer: Option<Buffer>,
    length: usize,
    return_to: Weak<OutputSlot>,
}
impl OwnedVerifiedChunk {
    pub(super) fn new(buffer: Buffer, length: usize, output: &Arc<OutputSlot>) -> Self {
        Self {
            buffer: Some(buffer),
            length,
            return_to: Arc::downgrade(output),
        }
    }
}
impl AsRef<[u8]> for OwnedVerifiedChunk {
    fn as_ref(&self) -> &[u8] {
        &self.buffer.as_ref().expect("owned output").bytes[..self.length]
    }
}
impl Drop for OwnedVerifiedChunk {
    fn drop(&mut self) {
        if let Some(output) = self.return_to.upgrade()
            && let Ok(mut slot) = output.buffer.lock()
        {
            *slot = self.buffer.take();
            output.ready.notify_one();
        }
    }
}
