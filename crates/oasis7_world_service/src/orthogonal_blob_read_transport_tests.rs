use super::*;
use crate::orthogonal_blob::ReadTransportSink;
use oasis7_cas::verified_retention::OrdinaryPhase;
use oasis7_proto::memory_budget::OrdinaryReservation;

#[derive(Clone, Copy, Debug)]
enum Mode {
    Success,
    Revoked,
    BodyError,
    TerminalError,
    TerminalUnwind,
    RefusePhase,
}

struct Carrier<'a> {
    fixture: &'a Storage,
    mode: Mode,
    credit: Option<OrdinaryReservation>,
    parts: usize,
    bytes: usize,
    finished: usize,
    aborted: usize,
    funded_cleanup: bool,
    funded_terminal: bool,
}

impl ReadTransportSink for Carrier<'_> {
    fn begin_phase(&mut self, phase: &mut OrdinaryPhase) -> io::Result<()> {
        let bytes = if matches!(self.mode, Mode::RefusePhase) {
            usize::MAX
        } else {
            4096
        };
        self.credit = Some(
            phase
                .transport_credit(bytes)
                .map_err(|_| io::ErrorKind::OutOfMemory)?,
        );
        Ok(())
    }
    fn part(&mut self, chunk: &[u8]) -> io::Result<()> {
        self.parts += 1;
        self.bytes += chunk.len();
        match self.mode {
            Mode::Revoked => self.fixture.revoke(),
            Mode::BodyError => return Err(io::ErrorKind::BrokenPipe.into()),
            _ => {}
        }
        Ok(())
    }
    fn finish(&mut self) -> io::Result<()> {
        self.finished += 1;
        self.funded_terminal = self.fixture.budget.used() > INDEX_BYTES + 4096
            && self.fixture.provider.expire(1000).is_err()
            && self.fixture.current.fixture.try_lock().is_ok();
        match self.mode {
            Mode::TerminalError => Err(io::ErrorKind::BrokenPipe.into()),
            Mode::TerminalUnwind => panic!("intentional carrier terminal unwind"),
            _ => Ok(()),
        }
    }
    fn abort(&mut self) {
        self.aborted += 1;
        self.funded_cleanup = self.fixture.budget.used() > INDEX_BYTES + 4096;
        drop(self.credit.take());
    }
}

#[test]
fn concrete_transport_keeps_the_read_phase_on_completion_failure_and_unwind() {
    for mode in [
        Mode::Success,
        Mode::Revoked,
        Mode::BodyError,
        Mode::TerminalError,
        Mode::TerminalUnwind,
        Mode::RefusePhase,
    ] {
        let fixture = Storage::new();
        let data = vec![21; 512];
        fixture.upload(&data);
        let token = fixture.read_token(&data);
        let mut sink = Carrier {
            fixture: &fixture,
            mode,
            credit: None,
            parts: 0,
            bytes: 0,
            finished: 0,
            aborted: 0,
            funded_cleanup: false,
            funded_terminal: false,
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            fixture
                .provider
                .read_transport_sink(&fixture.current, &token, &mut sink)
        }));
        match mode {
            Mode::Success => assert_eq!(result.unwrap().unwrap().byte_len(), data.len() as u32),
            Mode::Revoked => assert!(matches!(result.unwrap(), Err(BlobError::Authority(_)))),
            Mode::BodyError | Mode::RefusePhase => {
                assert!(matches!(
                    result.unwrap(),
                    Err(BlobError::Retention(RetentionError::Storage(_)))
                ));
            }
            Mode::TerminalError => assert!(matches!(result.unwrap(), Err(BlobError::Stream(_)))),
            Mode::TerminalUnwind => assert!(result.is_err()),
        }
        let reached_terminal = matches!(
            mode,
            Mode::Success | Mode::TerminalError | Mode::TerminalUnwind
        );
        assert_eq!(sink.finished, usize::from(reached_terminal), "{mode:?}");
        assert_eq!(sink.funded_terminal, reached_terminal, "{mode:?}");
        match mode {
            Mode::RefusePhase => assert_eq!((sink.parts, sink.bytes), (0, 0)),
            Mode::Revoked | Mode::BodyError => {
                assert_eq!(sink.parts, 1);
                assert!((1..=data.len()).contains(&sink.bytes));
            }
            _ => {
                assert!(sink.parts > 0);
                assert_eq!(sink.bytes, data.len(), "{mode:?}");
            }
        }
        assert_eq!(sink.aborted, 1, "{mode:?}");
        assert!(sink.funded_cleanup, "{mode:?}");
        assert!(sink.credit.is_none(), "{mode:?}");
        assert_eq!(fixture.budget.used(), INDEX_BYTES, "{mode:?}");
        if !matches!(mode, Mode::Revoked) {
            fixture
                .provider
                .read(&fixture.current, &token, |_| Ok(()))
                .unwrap();
        }
    }
}
