//! One synchronous writer owns phase handoff, final IO and failure cleanup.
use super::*;

pub(crate) enum ReadFailure<'a> {
    Blob(&'a BlobError),
    Retention(&'a RetentionError),
}
/// No authority or storage eligibility is granted by implementing this trait.
/// Native and TLS carriers must use their actual backing owners. Cleanup must
/// be idempotent and must not perform IO; normal rejection IO is separate.
pub(crate) trait ReadTransportSink {
    fn begin_phase(&mut self, phase: &mut OrdinaryPhase) -> io::Result<()>;
    fn part(&mut self, bytes: &[u8]) -> io::Result<()>;
    fn finish(&mut self) -> io::Result<()>;
    fn failed(&mut self, failure: ReadFailure<'_>);
    fn abort(&mut self);
}
pub(super) struct CallbackSink<F>(pub F);
impl<F: FnMut(Option<&[u8]>) -> io::Result<()>> ReadTransportSink for CallbackSink<F> {
    fn begin_phase(&mut self, _: &mut OrdinaryPhase) -> io::Result<()> {
        Ok(())
    }
    fn part(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.0(Some(bytes))
    }
    fn finish(&mut self) -> io::Result<()> {
        self.0(None)
    }
    fn failed(&mut self, _: ReadFailure<'_>) {}
    fn abort(&mut self) {}
}

pub(super) struct CheckedSink<'a, S: ReadTransportSink, C: Fn() -> Result<u64>> {
    sink: &'a mut S,
    check: C,
    denied: Option<BlobError>,
    active: bool,
    reported: bool,
}
impl<'a, S: ReadTransportSink, C: Fn() -> Result<u64>> CheckedSink<'a, S, C> {
    pub(super) fn new(sink: &'a mut S, check: C) -> Self {
        Self {
            sink,
            check,
            denied: None,
            active: false,
            reported: false,
        }
    }
    pub(super) fn take_denied(&mut self) -> Option<BlobError> {
        self.denied.take()
    }
    pub(super) fn check_final(&mut self) -> Result<()> {
        match (self.check)() {
            Ok(_) => Ok(()),
            Err(error) => {
                self.fail_blob(&error);
                Err(error)
            }
        }
    }
    pub(super) fn fail_blob(&mut self, error: &BlobError) {
        if self.reported {
            return;
        }
        self.reported = true;
        let cleanup = Cleanup(self);
        cleanup.0.sink.failed(ReadFailure::Blob(error));
    }
    pub(super) fn sink_part(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.sink.part(bytes)
    }
    pub(super) fn finish_unscoped(&mut self) -> io::Result<()> {
        self.sink.finish()
    }
    pub(super) fn finish(&mut self) -> io::Result<()> {
        // This guard is INSIDE CompletedAssetRead::finish's callback. It
        // destroys the physical flow before the completion's phase/asset lease
        // can drop, including a write error or panic from the carrier.
        let cleanup = Cleanup(self);
        cleanup.0.sink.finish()
    }
    fn abort_now(&mut self) {
        if std::mem::replace(&mut self.active, false) {
            self.sink.abort();
        }
    }
}
struct Cleanup<'a, 'b, S: ReadTransportSink, C: Fn() -> Result<u64>>(&'a mut CheckedSink<'b, S, C>);
impl<S: ReadTransportSink, C: Fn() -> Result<u64>> Drop for Cleanup<'_, '_, S, C> {
    fn drop(&mut self) {
        self.0.abort_now();
    }
}
impl<S: ReadTransportSink, C: Fn() -> Result<u64>> Drop for CheckedSink<'_, S, C> {
    fn drop(&mut self) {
        self.abort_now();
    }
}
impl<S: ReadTransportSink, C: Fn() -> Result<u64>> VerifiedAssetReadSink for CheckedSink<'_, S, C> {
    fn begin_phase(&mut self, phase: &mut OrdinaryPhase) -> io::Result<()> {
        self.active = true;
        self.sink.begin_phase(phase)
    }
    fn deliver(&mut self, chunk: OwnedVerifiedChunk) -> io::Result<()> {
        if let Err(error) = (self.check)() {
            if self.denied.is_none() {
                self.denied = Some(error);
            }
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.sink.part(chunk.as_ref())
    }
    fn failed(&mut self, error: &RetentionError) {
        if self.reported {
            return;
        }
        self.reported = true;
        // Borrow the original first cause; do not clone an owned diagnostic.
        let cleanup = Cleanup(self);
        let failure = match cleanup.0.denied.as_ref() {
            Some(error) => ReadFailure::Blob(error),
            None => ReadFailure::Retention(error),
        };
        cleanup.0.sink.failed(failure);
    }
    fn abort_phase(&mut self) {
        self.abort_now();
    }
}
