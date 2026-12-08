//! Real provider/decoder/slot plus physical backing; no TLS qualification.
use super::*;
use crate::orthogonal_blob::{ReadFailure, ReadTransportSink};
use oasis7_cas::verified_retention::OrdinaryPhase;
use oasis7_transport_storage::{Account, Buffer};
use std::{
    cell::Cell,
    convert::Infallible,
    panic::{AssertUnwindSafe, catch_unwind},
};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    Success,
    BeginError,
    BeginPanic,
    PartError,
    PartPanic,
    FinishError,
    FinishPanic,
}
struct Sink<'a> {
    fixture: &'a Storage,
    buffer: Option<Buffer<u8>>,
    mode: Mode,
    bytes: usize,
    failed: bool,
    aborted: &'a Cell<usize>,
    slot_held_during_abort: bool,
    backing_alive_at_abort: bool,
}
fn work(_: u64, _: u64) -> std::result::Result<(), Infallible> {
    Ok(())
}
impl Sink<'_> {
    fn pressure(&self) -> bool {
        // Fifteen actual uploads plus this actual read fill the original shared
        // pool. This fails if cleanup is moved after the real read slot release.
        matches!(
            self.fixture
                .provider
                .presign(&self.fixture.current, self.fixture.authorize(&[99])),
            Err(BlobError::Retention(RetentionError::Backpressure))
        )
    }
}
impl ReadTransportSink for Sink<'_> {
    fn begin_phase(&mut self, phase: &mut OrdinaryPhase) -> io::Result<()> {
        assert!(self.pressure());
        let credit = phase.transport_credit(8192).unwrap();
        assert!(credit.uses_budget(&self.fixture.budget));
        let destination = Account::from_ordinary_credit(&self.fixture.budget, credit, work)
            .unwrap_or_else(|_| panic!("exact phase source"));
        let buffer = self.buffer.as_mut().unwrap();
        let pointer = buffer.as_slice().as_ptr();
        buffer
            .try_move_backing_to(destination, work)
            .unwrap_or_else(|_| panic!("admitted backing transfer"));
        assert_eq!(buffer.as_slice().as_ptr(), pointer);
        assert_eq!(buffer.as_slice(), b"real transport backing");
        if self.mode == Mode::BeginPanic {
            panic!("intentional begin panic");
        }
        if self.mode == Mode::BeginError {
            return Err(io::ErrorKind::Interrupted.into());
        }
        Ok(())
    }
    fn part(&mut self, bytes: &[u8]) -> io::Result<()> {
        assert!(bytes.iter().all(|byte| *byte == 71));
        self.bytes += bytes.len();
        if self.mode == Mode::PartPanic {
            panic!("intentional part panic");
        }
        if self.mode == Mode::PartError {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        Ok(())
    }
    fn finish(&mut self) -> io::Result<()> {
        assert!(self.pressure());
        assert_eq!(self.bytes, 65536);
        assert!(
            self.buffer
                .as_ref()
                .unwrap()
                .backing_uses_budget(&self.fixture.budget)
        );
        if self.mode == Mode::FinishPanic {
            panic!("intentional finish panic");
        }
        if self.mode == Mode::FinishError {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        Ok(())
    }
    fn failed(&mut self, failure: ReadFailure<'_>) {
        assert!(self.pressure());
        assert!(!self.failed, "original failure is reported only once");
        self.failed = true;
        match failure {
            ReadFailure::Blob(_) | ReadFailure::Retention(_) => {}
        }
    }
    fn abort(&mut self) {
        // Record invariants and assert after catch_unwind: a diagnostic must
        // not create a second panic while deliberately testing unwind cleanup.
        self.slot_held_during_abort = self.pressure();
        self.backing_alive_at_abort = self.buffer.is_some();
        drop(self.buffer.take());
        self.aborted.set(self.aborted.get().saturating_add(1));
    }
}
#[test]
fn original_provider_keeps_slot_until_real_flow_cleanup_on_success_errors_and_unwind() {
    for mode in [
        Mode::Success,
        Mode::BeginError,
        Mode::BeginPanic,
        Mode::PartError,
        Mode::PartPanic,
        Mode::FinishError,
        Mode::FinishPanic,
    ] {
        let f = Storage::with_extra(Fixture::new(), 24 * 1024);
        let data = vec![71; 65536];
        f.upload(&data);
        let token = f.read_token(&data);
        let header = Account::prepaid(&f.budget, 24 * 1024, work).unwrap();
        let mut buffer = Buffer::from_account(header.try_clone(work).unwrap());
        buffer
            .try_extend_from_slice(b"real transport backing", work)
            .unwrap();
        let mut uploads = Vec::new();
        for n in 80..95 {
            let BlobAdmission::Upload(permit) =
                f.provider.presign(&f.current, f.authorize(&[n])).unwrap()
            else {
                panic!("fresh upload");
            };
            uploads.push(f.provider.start_upload(&f.current, permit).unwrap());
        }
        let aborted = Cell::new(0);
        let mut sink = Sink {
            fixture: &f,
            buffer: Some(buffer),
            mode,
            bytes: 0,
            failed: false,
            aborted: &aborted,
            slot_held_during_abort: false,
            backing_alive_at_abort: false,
        };
        let result = catch_unwind(AssertUnwindSafe(|| {
            f.provider
                .read_transport_leased_with_sink(&f.current, &token, &mut sink)
        }));
        match mode {
            Mode::Success => {
                assert!(result.unwrap().is_ok());
                assert!(!sink.failed);
            }
            Mode::BeginError | Mode::PartError => {
                assert!(result.unwrap().is_err());
                assert!(sink.failed);
            }
            Mode::FinishError => {
                assert!(result.unwrap().is_err());
            }
            _ => assert!(result.is_err()),
        }
        assert_eq!(aborted.get(), 1, "{mode:?}");
        assert!(sink.slot_held_during_abort, "{mode:?}");
        assert!(sink.backing_alive_at_abort, "{mode:?}");
        assert!(sink.buffer.is_none());
        drop(sink);
        drop(uploads);
        drop(header);
        assert_eq!(f.budget.used(), INDEX_BYTES, "{mode:?}");
        // Callback failure/panic must not classify the actual healthy CAS as a
        // decoder corruption. The original provider can immediately read again.
        f.provider.read(&f.current, &token, |_| Ok(())).unwrap();
    }
}
