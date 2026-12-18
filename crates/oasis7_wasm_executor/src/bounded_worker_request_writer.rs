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
            digest.update(b);
        }
        if b.len() > self.buf.len() - self.buf_len {
            if self.buf_len > 0 {
                self.inner.write_all(&self.buf[..self.buf_len])?;
                self.buf_len = 0;
            }
            if b.len() >= self.buf.len() {
                self.inner.write_all(b)?;
                return Ok(b.len());
            }
        }
        self.buf[self.buf_len..self.buf_len + b.len()].copy_from_slice(b);
        self.buf_len += b.len();
        Ok(b.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if self.buf_len > 0 {
            self.inner.write_all(&self.buf[..self.buf_len])?;
            self.buf_len = 0;
        }
        self.inner.flush()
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
}
