//! Dark: #9410. Read-only request checks for a pre-admitted replay sequence.
use super::{BoundedWorkerSandboxV1, WorkerExecutableV1, native_bound::NativeBoundRequestV1};
use oasis7_wasm_abi::ModuleCallRequest;
use sha2::{Digest, Sha256};
use std::{
    io::{self, Write},
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NativeReplayRequestErrorV1 {
    NotNativeBound,
    InvalidDescriptorLength,
    RequestTooLarge,
    Encoding,
    DigestMismatch,
    WorkRefused,
    Cancelled,
}
use NativeReplayRequestErrorV1 as Error;

struct Check<'a> {
    stop: &'a AtomicBool,
    cancelled: &'a mut dyn FnMut() -> bool,
    work: &'a mut dyn FnMut(u64, u64) -> bool,
    left: u64,
    hash: Sha256,
    refusal: Option<Error>,
}

impl Check<'_> {
    fn poll(&mut self) -> Result<(), Error> {
        if self.stop.load(Ordering::Acquire)
            || (self.cancelled)()
            || self.stop.load(Ordering::Acquire)
        {
            return Err(Error::Cancelled);
        }
        Ok(())
    }

    fn charge(&mut self, bytes: u64) -> Result<(), Error> {
        if !(self.work)(1, bytes) {
            return Err(Error::WorkRefused);
        }
        // A successful charge can still arm either cancellation source.
        self.poll()
    }

    fn consume(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let len = bytes.len() as u64;
        self.poll()?;
        self.charge(len)?;
        self.left = self.left.checked_sub(len).ok_or(Error::RequestTooLarge)?;
        self.charge(len)?;
        self.hash.update(bytes);
        Ok(())
    }
}

impl Write for Check<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        // Match the physical writer's maximum chunk and separate encoding
        // and digest charges. Never materialize the complete request.
        let bytes = &bytes[..bytes.len().min(64 << 10)];
        if let Err(error) = self.consume(bytes) {
            self.refusal = Some(error);
            return Err(io::ErrorKind::Other.into());
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<A> BoundedWorkerSandboxV1<'_, A> {
    /// Check only the exact native-bound request bytes before any dispatch.
    /// Pass the continuing work and cancellation callbacks for every request.
    /// This additional scan consumes work independently of the real write.
    ///
    /// Success does not verify the executable, descriptor contents, execution
    /// authority or output. Keep the replay digest check at dispatch.
    pub fn check_native_replay_request_v1(
        &self,
        request: &ModuleCallRequest,
        expected: [u8; 32],
        cancelled: &mut impl FnMut() -> bool,
        work: &mut impl FnMut(u64, u64) -> bool,
    ) -> Result<(), NativeReplayRequestErrorV1> {
        let mut check = Check {
            stop: self.cancelled,
            cancelled,
            work,
            left: self.limits.max_request_bytes,
            hash: Sha256::new(),
            refusal: None,
        };
        check.poll()?;
        let WorkerExecutableV1::NativeBoundSealedFd { descriptor, .. } = &self.executable else {
            return Err(Error::NotNativeBound);
        };
        if descriptor.is_empty() || descriptor.len() > 1 << 20 {
            return Err(Error::InvalidDescriptorLength);
        }
        let payload = NativeBoundRequestV1 {
            request,
            descriptor,
        };
        if serde_cbor::to_writer(&mut check, &payload).is_err() {
            return Err(check.refusal.unwrap_or(Error::Encoding));
        }
        check.poll()?;
        check.charge(32)?;
        if <[u8; 32]>::from(check.hash.finalize()) != expected {
            return Err(Error::DigestMismatch);
        }
        Ok(())
    }
}
