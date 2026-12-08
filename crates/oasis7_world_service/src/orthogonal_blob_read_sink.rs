//! The current authority and verified CAS phase meet at one terminal write.
use super::*;

pub(crate) trait ReadTransportSink {
    fn begin_phase(&mut self, phase: &mut OrdinaryPhase) -> io::Result<()>;
    fn part(&mut self, bytes: &[u8]) -> io::Result<()>;
    fn finish(&mut self) -> io::Result<()>;
    /// Destroy retained carrier storage without writing to the connection.
    fn abort(&mut self);
}

pub(super) struct CallbackSink<F>(pub(super) F);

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
    fn abort(&mut self) {}
}

pub(super) struct CheckedSink<'a, S: ReadTransportSink, C> {
    sink: &'a mut S,
    check: C,
    denied: Option<BlobError>,
    active: bool,
}

impl<'a, S: ReadTransportSink, C: Fn() -> Result<u64>> CheckedSink<'a, S, C> {
    pub(super) fn new(sink: &'a mut S, check: C) -> Self {
        Self {
            sink,
            check,
            denied: None,
            active: false,
        }
    }

    pub(super) fn take_denied(&mut self) -> Option<BlobError> {
        self.denied.take()
    }

    fn qualify(&mut self) -> io::Result<()> {
        if let Err(error) = (self.check)() {
            self.denied = Some(error);
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(())
    }

    pub(super) fn finish(&mut self) -> io::Result<()> {
        // This runs inside CompletedAssetRead::finish. Even a panic during
        // the current authority read or transport write drops the flow first.
        let cleanup = Cleanup(self);
        cleanup.0.qualify()?;
        cleanup.0.sink.finish()
    }
}

impl<S: ReadTransportSink, C> CheckedSink<'_, S, C> {
    fn abort_now(&mut self) {
        if std::mem::replace(&mut self.active, false) {
            self.sink.abort();
        }
    }
}

struct Cleanup<'call, 'sink, S: ReadTransportSink, C>(&'call mut CheckedSink<'sink, S, C>);

impl<S: ReadTransportSink, C> Drop for Cleanup<'_, '_, S, C> {
    fn drop(&mut self) {
        self.0.abort_now();
    }
}

impl<S: ReadTransportSink, C> Drop for CheckedSink<'_, S, C> {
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
        self.qualify()?;
        // The canonical World borrow ends before slow socket output.
        self.sink.part(chunk.as_ref())
    }
    fn failed(&mut self, _: &RetentionError) {}
    fn abort_phase(&mut self) {
        self.abort_now();
    }
}
