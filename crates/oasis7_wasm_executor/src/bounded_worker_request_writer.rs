use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) const REQUEST_WRITE_BUF_BYTES: usize = 8 << 10;

pub(super) struct BoundedRequestWriter<'a, W, C, F> {
    pub(super) inner: W,
    pub(super) buf: [u8; REQUEST_WRITE_BUF_BYTES],
    pub(super) buf_len: usize,
    pub(super) left: u64,
    pub(super) cancelled: &'a AtomicBool,
    pub(super) extra: &'a mut C,
    pub(super) work: &'a mut F,
    #[cfg(feature = "wasmtime")]
    pub(super) digest: Option<sha2::Sha256>,
    #[cfg(feature = "worker-request-bench")]
    pub(super) digest_probe:
        Option<crate::prepared_worker::benchmark::catalog::reference::DigestProbe>,
}

// The benchmark reuses the existing buffer. Pass-through writes (including
// a 64 KiB prefix) and the final partial block must also be covered, once.
#[cfg(feature = "worker-request-bench")]
#[inline]
fn digest_block(
    probe: &mut Option<crate::prepared_worker::benchmark::catalog::reference::DigestProbe>,
    digest: &mut Option<sha2::Sha256>,
    block: &[u8],
) {
    use sha2::Digest;
    if let Some(p) = probe.as_mut().filter(|p| p.buffered) {
        digest.as_mut().expect("metered request").update(block);
        p.updated(block.len());
    }
}

impl<W: Write, C: FnMut() -> bool, F: FnMut(u64, u64) -> bool> Write
    for BoundedRequestWriter<'_, W, C, F>
{
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if self.cancelled.load(Ordering::Acquire) || (self.extra)() {
            return Err(std::io::Error::other("cancelled"));
        }
        let b = &b[..b.len().min(64 << 10)];
        if !(self.work)(1, b.len() as u64) {
            return Err(std::io::Error::other("worker request work"));
        }
        self.left = self
            .left
            .checked_sub(b.len() as u64)
            .ok_or_else(|| std::io::Error::other("request bound"))?;
        #[cfg(feature = "wasmtime")]
        if let Some(digest) = &mut self.digest {
            use sha2::Digest;
            if !(self.work)(1, b.len() as u64) {
                return Err(std::io::Error::other("worker request digest work"));
            }
            // Keep the debit above at the exact serializer boundary. Only
            // successful writes can contribute to a published request.
            #[cfg(not(feature = "worker-request-bench"))]
            digest.update(b);
            #[cfg(feature = "worker-request-bench")]
            if self.digest_probe.as_mut().is_none_or(|p| p.segment()) {
                digest.update(b);
                if let Some(probe) = &mut self.digest_probe {
                    probe.updated(b.len());
                }
            }
        }
        if b.len() > self.buf.len() - self.buf_len {
            self.drain_buffer()?;
            if b.len() >= self.buf.len() {
                self.inner.write_all(b)?;
                #[cfg(feature = "worker-request-bench")]
                digest_block(&mut self.digest_probe, &mut self.digest, b);
                return Ok(b.len());
            }
        }
        self.buf[self.buf_len..self.buf_len + b.len()].copy_from_slice(b);
        self.buf_len += b.len();
        Ok(b.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.drain_buffer()?;
        self.inner.flush()
    }
}

impl<W: Write, C, F> BoundedRequestWriter<'_, W, C, F> {
    fn drain_buffer(&mut self) -> std::io::Result<()> {
        if self.buf_len > 0 {
            let block = &self.buf[..self.buf_len];
            self.inner.write_all(block)?;
            #[cfg(feature = "worker-request-bench")]
            digest_block(&mut self.digest_probe, &mut self.digest, block);
            self.buf_len = 0;
        }
        Ok(())
    }
}

#[cfg(test)]
mod request_writer_tests {
    use super::*;

    #[derive(Default)]
    struct CountingWriter {
        bytes: Vec<u8>,
        write_calls: usize,
        flushes: usize,
    }

    impl Write for CountingWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.write_calls += 1;
            self.bytes.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            self.flushes += 1;
            Ok(())
        }
    }

    #[test]
    fn coalesces_small_writes_without_changing_bytes_or_work_accounting() {
        let stop = AtomicBool::new(false);
        let mut extra = || false;
        let mut work_bytes = 0u64;
        let mut work = |visits: u64, bytes: u64| {
            assert_eq!(visits, 1);
            work_bytes += bytes;
            true
        };
        let mut writer = BoundedRequestWriter {
            inner: CountingWriter::default(),
            buf: [0u8; REQUEST_WRITE_BUF_BYTES],
            buf_len: 0,
            left: 8192,
            cancelled: &stop,
            extra: &mut extra,
            work: &mut work,
            #[cfg(feature = "wasmtime")]
            digest: None,
            #[cfg(feature = "worker-request-bench")]
            digest_probe: None,
        };
        for i in 0..4225usize {
            writer.write_all(&[(i % 251) as u8]).unwrap();
        }
        assert_eq!(writer.inner.write_calls, 0);
        writer.flush().unwrap();
        assert_eq!(writer.inner.write_calls, 1);
        assert_eq!(writer.inner.flushes, 1);
        assert_eq!(writer.inner.bytes.len(), 4225);
        for (i, byte) in writer.inner.bytes.iter().enumerate() {
            assert_eq!(*byte, (i % 251) as u8);
        }
        assert_eq!(work_bytes, 4225);
    }

    #[test]
    fn enforces_bound_and_cancellation_without_flushing_on_drop() {
        let stop = AtomicBool::new(false);
        let mut extra = || false;
        let mut work = |_: u64, _: u64| true;
        let mut writer = BoundedRequestWriter {
            inner: CountingWriter::default(),
            buf: [0u8; REQUEST_WRITE_BUF_BYTES],
            buf_len: 0,
            left: 4,
            cancelled: &stop,
            extra: &mut extra,
            work: &mut work,
            #[cfg(feature = "wasmtime")]
            digest: None,
            #[cfg(feature = "worker-request-bench")]
            digest_probe: None,
        };
        writer.write_all(b"abc").unwrap();
        assert!(writer.write_all(b"de").is_err());
        assert_eq!(writer.inner.write_calls, 0);
        drop(writer);

        stop.store(true, Ordering::Release);
        let mut writer = BoundedRequestWriter {
            inner: CountingWriter::default(),
            buf: [0u8; REQUEST_WRITE_BUF_BYTES],
            buf_len: 0,
            left: 64,
            cancelled: &stop,
            extra: &mut extra,
            work: &mut work,
            #[cfg(feature = "wasmtime")]
            digest: None,
            #[cfg(feature = "worker-request-bench")]
            digest_probe: None,
        };
        assert!(writer.write_all(b"a").is_err());
        assert_eq!(writer.inner.write_calls, 0);
    }

    #[test]
    fn handles_chunks_larger_than_buffer_in_order() {
        let stop = AtomicBool::new(false);
        let mut extra = || false;
        let mut work = |_: u64, _: u64| true;
        let mut writer = BoundedRequestWriter {
            inner: CountingWriter::default(),
            buf: [0u8; REQUEST_WRITE_BUF_BYTES],
            buf_len: 0,
            left: 32 << 10,
            cancelled: &stop,
            extra: &mut extra,
            work: &mut work,
            #[cfg(feature = "wasmtime")]
            digest: None,
            #[cfg(feature = "worker-request-bench")]
            digest_probe: None,
        };
        let big = vec![0x7au8; REQUEST_WRITE_BUF_BYTES + 123];
        writer.write_all(b"head").unwrap();
        writer.write_all(&big).unwrap();
        writer.write_all(b"tail").unwrap();
        writer.flush().unwrap();
        assert_eq!(writer.inner.write_calls, 3);
        assert_eq!(&writer.inner.bytes[..4], b"head");
        assert_eq!(&writer.inner.bytes[4..4 + big.len()], big.as_slice());
        assert_eq!(&writer.inner.bytes[4 + big.len()..], b"tail");
    }
    #[cfg(feature = "worker-request-bench")]
    #[test]
    fn buffered_digest_matches_bytes_limits_errors_and_every_callback() {
        use crate::prepared_worker::benchmark::catalog::reference::DigestProbe;
        use sha2::{Digest, Sha256};
        use std::cell::RefCell;

        #[derive(Debug, PartialEq)]
        struct Outcome {
            bytes: Vec<u8>,
            writes: usize,
            left: u64,
            pending: usize,
            events: Vec<Option<(u64, u64)>>,
            error: Option<String>,
            hash: Option<[u8; 32]>,
        }

        let run = |mode: Option<bool>, limit: u64, fail: usize| {
            let events = RefCell::new(Vec::new());
            let event = |ev| {
                let mut log = events.borrow_mut();
                log.push(ev);
                log.len() == fail
            };
            let mut writer = BoundedRequestWriter {
                inner: CountingWriter::default(),
                buf: [0; REQUEST_WRITE_BUF_BYTES],
                buf_len: 0,
                left: limit,
                cancelled: &AtomicBool::new(false),
                extra: &mut || event(None),
                work: &mut |v, b| !event(Some((v, b))),
                digest: Some(Sha256::new()),
                digest_probe: mode.map(DigestProbe::new),
            };
            let result = (|| -> std::io::Result<()> {
                writer.write_all(&[1; REQUEST_WRITE_BUF_BYTES - 1])?;
                writer.write_all(&[2])?;
                writer.write_all(&[3, 4])?;
                writer.write_all(&vec![5; REQUEST_WRITE_BUF_BYTES + 1])?;
                writer.write_all(&vec![6; (64 << 10) + 3])?;
                writer.flush()?;
                writer.flush()?;
                writer.write_all(b"tail")?;
                writer.flush()
            })();
            let hash = result
                .is_ok()
                .then(|| writer.digest.take().unwrap().finalize().into());
            Outcome {
                bytes: writer.inner.bytes,
                writes: writer.inner.write_calls,
                left: writer.left,
                pending: writer.buf_len,
                error: result.err().map(|e| e.to_string()),
                hash,
                events: events.into_inner(),
            }
        };
        let full = run(None, u64::MAX, 0);
        assert_eq!(full.hash, Some(Sha256::digest(&full.bytes).into()));
        let n = full.bytes.len() as u64;
        assert_eq!(full.events.len(), 21);
        for (limit, fail) in (0..=full.events.len()).map(|i| (n, i)).chain([
            (0, 0),
            (8191, 0),
            (8192, 0),
            (n - 1, 0),
        ]) {
            let expected = run(None, limit, fail);
            assert_eq!(expected.error.is_none(), fail == 0 && limit == n);
            for mode in [false, true] {
                assert_eq!(
                    run(Some(mode), limit, fail),
                    expected,
                    "limit={limit} fail={fail}"
                );
            }
        }
    }

    #[cfg(feature = "worker-request-bench")]
    #[test]
    fn buffered_digest_covers_cbor_tiny_segments_and_short_writes() {
        use crate::prepared_worker::benchmark::catalog::reference::DigestProbe;
        use sha2::{Digest, Sha256};
        struct Short(Vec<u8>);
        impl Write for Short {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                let n = b.len().min(37);
                self.0.extend_from_slice(&b[..n]);
                Ok(n)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let data: Vec<u8> = (0..=255).cycle().take(18_000).collect();
        let expected = serde_cbor::to_vec(&data).unwrap();
        let mut calls = Vec::new();
        for buffered in [false, true] {
            let mut work = Vec::new();
            let mut writer = BoundedRequestWriter {
                inner: Short(Vec::new()),
                buf: [0; REQUEST_WRITE_BUF_BYTES],
                buf_len: 0,
                left: expected.len() as u64,
                cancelled: &AtomicBool::new(false),
                extra: &mut || false,
                work: &mut |v, b| {
                    work.push((v, b));
                    true
                },
                digest: Some(Sha256::new()),
                digest_probe: Some(DigestProbe::new(buffered)),
            };
            serde_cbor::to_writer(&mut writer, &data).unwrap();
            writer.flush().unwrap();
            assert_eq!(writer.left, 0);
            assert_eq!(writer.inner.0, expected);
            assert_eq!(writer.digest.unwrap().finalize(), Sha256::digest(&expected));
            assert!(work.len() >= 2 * data.len());
            calls.push(work);
        }
        assert_eq!(calls[0], calls[1]);
    }

    #[cfg(feature = "worker-request-bench")]
    #[test]
    fn buffered_digest_preserves_partial_write_and_flush_errors() {
        use crate::prepared_worker::benchmark::catalog::reference::DigestProbe;
        use sha2::Digest;
        struct Sink(usize);
        impl Write for Sink {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                let n = b.len().min(self.0);
                if n == 0 {
                    return Err(std::io::Error::other("sink write"));
                }
                self.0 -= n;
                Ok(n)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Err(std::io::Error::other("sink flush"))
            }
        }
        let run = |mode: Option<bool>, limit| {
            let mut events = Vec::new();
            let mut writer = BoundedRequestWriter {
                inner: Sink(limit),
                buf: [0; REQUEST_WRITE_BUF_BYTES],
                buf_len: 0,
                left: u64::MAX,
                cancelled: &AtomicBool::new(false),
                extra: &mut || false,
                work: &mut |v, b| {
                    events.push((v, b));
                    true
                },
                digest: Some(sha2::Sha256::new()),
                digest_probe: mode.map(DigestProbe::new),
            };
            let err = (|| {
                writer.write_all(b"prefix")?;
                writer.write_all(&[4; REQUEST_WRITE_BUF_BYTES])?;
                writer.write_all(b"tail")?;
                writer.flush()
            })()
            .unwrap_err();
            (
                err.to_string(),
                writer.left,
                writer.buf_len,
                writer.inner.0,
                events,
            )
        };
        let end = 6 + REQUEST_WRITE_BUF_BYTES + 4;
        for limit in [2, 7, end - 1, end] {
            let expected = run(None, limit);
            assert_eq!(
                expected.0,
                if limit == end {
                    "sink flush"
                } else {
                    "sink write"
                }
            );
            for mode in [false, true] {
                assert_eq!(run(Some(mode), limit), expected);
            }
        }
    }
}
