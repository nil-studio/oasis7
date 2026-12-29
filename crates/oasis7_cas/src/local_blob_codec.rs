use std::{
    cell::{Cell, RefCell},
    fs::File,
    io::{self, BufReader, Read, Write},
};
#[path = "local_blob_decode_operation.rs"]
mod operation;

use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use sha2::{Digest, Sha256};
use zstd::stream::raw::{InBuffer, Operation, OutBuffer, WriteBuf};

const ONLINE_IO_BYTES: usize = 8192;

use crate::{
    COMPRESSED_BLOB_HEADER_LEN, COMPRESSED_BLOB_MAGIC, HashAlgorithm, WorldError, validate_hash,
};

fn is_compressed_header(prefix: &[u8], expected_hash: &str) -> bool {
    prefix.len() == COMPRESSED_BLOB_HEADER_LEN
        && prefix.starts_with(COMPRESSED_BLOB_MAGIC)
        && &prefix[16..] == expected_hash.as_bytes()
}

/// Read one admitted native file and charge the original bytes, including a
/// single growth probe. Pass the already-read magic to the codec unchanged.
pub(super) fn read_paid_blake3_file<T>(
    mut file: File,
    hash: &str,
    maximum: usize,
    memory: &MemoryBudget,
    physical_bytes: &mut u64,
    decoder_budget_error: &'static str,
    consume: impl FnOnce(&mut dyn Read) -> io::Result<T>,
) -> Result<(T, BlobReadReceipt), WorldError> {
    let mut prefix = [0; COMPRESSED_BLOB_HEADER_LEN];
    let length = file.metadata()?.len();
    let maximum_wrapped = crate::COMPRESSED_BLOB_HEADER_LEN
        .checked_add(zstd::zstd_safe::compress_bound(maximum))
        .ok_or_else(|| invalid("retained local blob physical length"))?
        as u64;
    if length == 0 || length > maximum_wrapped {
        return Err(invalid("retained local blob physical length"));
    }
    let with_probe = length
        .checked_add(1)
        .ok_or_else(|| invalid("retained local blob physical length"))?;
    *physical_bytes = physical_bytes
        .checked_sub(with_probe)
        .ok_or_else(|| invalid("retained local blob physical read budget"))?;
    let prefix_len = length.min(prefix.len() as u64) as usize;
    let prefix = &mut prefix[..prefix_len];
    file.read_exact(prefix)?;
    let _decoder = if is_compressed_header(prefix, hash) {
        Some(
            memory
                .reserve(
                    crate::verified_retention::PREPARATION_BYTES,
                    MemoryClass::Ordinary,
                )
                .map_err(|_| invalid(decoder_budget_error))?,
        )
    } else {
        if length > maximum as u64 {
            return Err(invalid("retained raw blob physical length"));
        }
        None
    };
    let mut bounded = (&mut file).take(length - prefix_len as u64);
    let result = decode_local_blob_with(
        HashAlgorithm::Blake3,
        hash,
        io::Cursor::new(&*prefix).chain(&mut bounded),
        maximum,
        Some(23),
        consume,
    )?;
    if bounded.limit() != 0 || file.read(&mut [0])? != 0 {
        return Err(invalid("retained local blob length changed"));
    }
    Ok(result)
}

type WorkCallback<'a> = dyn FnMut(u64, u64) -> io::Result<()> + 'a;
struct VerifyWork<'a>(RefCell<&'a mut WorkCallback<'a>>);
impl VerifyWork<'_> {
    fn pay(&self, bytes: usize) -> io::Result<()> {
        // Do not let the Read adapters retry a cancellation reported as EINTR.
        (self.0.borrow_mut())(1 + (bytes as u64).div_ceil(64), bytes as u64)
            .map_err(io::Error::other)
    }
}

struct PaidInput<'a, 'budget, R> {
    source: R,
    work: &'a VerifyWork<'budget>,
}
impl<R: Read> Read for PaidInput<'_, '_, R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let len = out.len().min(ONLINE_IO_BYTES);
        self.work.pay(len)?;
        self.source.read(&mut out[..len])
    }
}

/// The caller already holds the only retention guard and reserved the complete
/// online decoder workspace. Limit the wire extent, authenticated content and
/// every native decode step independently before minting a retry proof.
pub(super) fn verify_paid_online_file(
    hash: &str,
    mut file: File,
    expected: usize,
    physical_bytes: &mut u64,
    work: &mut dyn FnMut(u64, u64) -> io::Result<()>,
) -> Result<(), WorldError> {
    let length = file.metadata()?.len();
    let bound = zstd::zstd_safe::compress_bound(expected);
    let limit = COMPRESSED_BLOB_HEADER_LEN
        .checked_add(bound)
        .ok_or_else(|| invalid("paid CAS physical blob size"))?;
    if length == 0 || bound == 0 || length > limit as u64 {
        return Err(invalid("paid CAS physical blob size"));
    }
    *physical_bytes = length
        .checked_add(1)
        .and_then(|bytes| physical_bytes.checked_sub(bytes))
        .ok_or_else(|| invalid("paid CAS physical read budget"))?;
    let work = VerifyWork(RefCell::new(work));
    let mut input = (&mut file).take(length);
    let (_, receipt) = decode_observed(
        HashAlgorithm::Blake3,
        hash,
        PaidInput {
            source: &mut input,
            work: &work,
        },
        expected,
        Some(ONLINE_WINDOW_LOG),
        DecodeObservation {
            context: &mut None,
            exceeded: &Cell::new(false),
            work: Some(&work),
        },
        |reader| {
            let mut out = [0; ONLINE_IO_BYTES];
            while reader.read(&mut out)? != 0 {}
            Ok(())
        },
    )?;
    work.pay(1)?;
    if input.limit() != 0 || file.read(&mut [0])? != 0 || receipt.decoded_bytes != expected {
        return Err(invalid("paid CAS exact blob length"));
    }
    Ok(())
}

// The pinned zstd buffered decoder has a bounded block/window and bounded
// offered input/output. Include one native block even when a small output
// slice only drains part of the block. Also poll between buffered frames.
struct PaidDecoder<'a, 'budget, D> {
    decoder: D,
    work: &'a VerifyWork<'budget>,
}
impl<D: Operation> Operation for PaidDecoder<'_, '_, D> {
    fn run<C: WriteBuf + ?Sized>(
        &mut self,
        input: &mut InBuffer<'_>,
        output: &mut OutBuffer<'_, C>,
    ) -> io::Result<usize> {
        self.work
            .pay((1 << ONLINE_WINDOW_LOG) + input.src.len() + output.capacity())?;
        self.decoder.run(input, output)
    }
    fn reinit(&mut self) -> io::Result<()> {
        self.work.pay(0)?;
        self.decoder.reinit()
    }
    fn finish<C: WriteBuf + ?Sized>(
        &mut self,
        output: &mut OutBuffer<'_, C>,
        finished: bool,
    ) -> io::Result<usize> {
        self.work.pay(0)?;
        self.decoder.finish(output, finished)
    }
}

struct DecodeObservation<'a, 'budget> {
    context: &'a mut Option<zstd::zstd_safe::DCtx<'static>>,
    exceeded: &'a Cell<bool>,
    work: Option<&'a VerifyWork<'budget>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobReadReceipt {
    pub decoded_bytes: usize,
    pub content_hash: String,
}

/// Decode and verify a raw or O7CBLOB1 blob from an already authorized reader.
/// Output is provisional until this function succeeds; callers must discard it
/// on error. No paths, caches, pins, or files are opened or written by this codec.
pub fn decode_local_blob_into<R: Read, W: Write>(
    algorithm: HashAlgorithm,
    expected_hash: &str,
    input: R,
    mut output: W,
    max_decoded_bytes: usize,
) -> Result<BlobReadReceipt, WorldError> {
    decode_local_blob_with(
        algorithm,
        expected_hash,
        input,
        max_decoded_bytes,
        None,
        |reader| std::io::copy(reader, &mut output).map(|_| ()),
    )
    .map(|(_, receipt)| receipt)
}

/// Consume provisional decoded bytes without an intermediate whole-blob Vec.
/// The result is returned only after EOF, length and hash verification. The
/// consumer must not publish provisional data or ignore read errors. A window
/// limit bounds zstd's history allocation; None preserves the general codec's
/// existing compatibility. This grants no path or material authority.
pub fn decode_local_blob_with<R: Read, T>(
    algorithm: HashAlgorithm,
    expected_hash: &str,
    input: R,
    max_decoded_bytes: usize,
    max_window_log: Option<u32>,
    consume: impl FnOnce(&mut dyn Read) -> std::io::Result<T>,
) -> Result<(T, BlobReadReceipt), WorldError> {
    decode_with_context(
        algorithm,
        expected_hash,
        input,
        max_decoded_bytes,
        max_window_log,
        &mut None,
        consume,
    )
}
fn decode_with_context<R: Read, T>(
    algorithm: HashAlgorithm,
    expected_hash: &str,
    input: R,
    max_decoded_bytes: usize,
    max_window_log: Option<u32>,
    context: &mut Option<zstd::zstd_safe::DCtx<'static>>,
    consume: impl FnOnce(&mut dyn Read) -> std::io::Result<T>,
) -> Result<(T, BlobReadReceipt), WorldError> {
    decode_observed(
        algorithm,
        expected_hash,
        input,
        max_decoded_bytes,
        max_window_log,
        DecodeObservation {
            context,
            exceeded: &Cell::new(false),
            work: None,
        },
        consume,
    )
}
pub(super) enum OnlineDecodeError {
    Window(WorldError),
    Other(WorldError),
}
pub(super) fn verify_online<R: Read>(
    hash: &str,
    input: R,
    length: u32,
) -> Result<BlobReadReceipt, OnlineDecodeError> {
    verify_online_with(hash, input, length, |r| {
        std::io::copy(r, &mut std::io::sink()).map(|_| ())
    })
    .map(|(_, receipt)| receipt)
}
pub(super) fn verify_online_with<R: Read, T>(
    hash: &str,
    input: R,
    length: u32,
    consume: impl FnOnce(&mut dyn Read) -> std::io::Result<T>,
) -> Result<(T, BlobReadReceipt), OnlineDecodeError> {
    let exceeded = Cell::new(false);
    decode_observed(
        HashAlgorithm::Blake3,
        hash,
        input,
        length as usize,
        Some(ONLINE_WINDOW_LOG),
        DecodeObservation {
            context: &mut None,
            exceeded: &exceeded,
            work: None,
        },
        consume,
    )
    .map_err(|error| {
        if exceeded.get() {
            OnlineDecodeError::Window(error)
        } else {
            OnlineDecodeError::Other(error)
        }
    })
}
fn decode_observed<R: Read, T>(
    algorithm: HashAlgorithm,
    expected_hash: &str,
    mut input: R,
    max_decoded_bytes: usize,
    max_window_log: Option<u32>,
    DecodeObservation {
        context,
        exceeded,
        work,
    }: DecodeObservation<'_, '_>,
    consume: impl FnOnce(&mut dyn Read) -> std::io::Result<T>,
) -> Result<(T, BlobReadReceipt), WorldError> {
    validate_hash(expected_hash)?;
    let mut prefix = Vec::with_capacity(COMPRESSED_BLOB_HEADER_LEN);
    input
        .by_ref()
        .take(COMPRESSED_BLOB_HEADER_LEN as u64)
        .read_to_end(&mut prefix)?;
    // A raw blob may share the magic prefix; only the complete CID-bound
    // header selects compression. Every raw fallback still checks final CID.
    let expected_len = if is_compressed_header(&prefix, expected_hash) {
        let length = u64::from_le_bytes(prefix[8..16].try_into().expect("fixed header"));
        if length > max_decoded_bytes as u64 {
            return Err(invalid(
                "ResourceLimited: decoded blob length exceeds budget",
            ));
        }
        Some(length)
    } else {
        None
    };
    let raw = std::io::Cursor::new(prefix).chain(input);
    let reader: Box<dyn Read + '_> = if expected_len.is_some() {
        // Drop the consumed header; the remainder is the zstd stream.
        let mut raw = raw;
        std::io::copy(
            &mut raw.by_ref().take(COMPRESSED_BLOB_HEADER_LEN as u64),
            &mut std::io::sink(),
        )?;
        let capacity = decoder_input_capacity(max_window_log);
        let context = match context {
            Some(context) => context,
            empty @ None => empty.insert(
                zstd::zstd_safe::DCtx::try_create()
                    .ok_or_else(|| std::io::Error::other("zstd context allocation"))?,
            ),
        };
        if let Some(log) = max_window_log {
            context
                .set_parameter(zstd::zstd_safe::DParameter::WindowLogMax(log))
                .map_err(|code| std::io::Error::other(zstd::zstd_safe::get_error_name(code)))?;
            let input = BufReader::with_capacity(capacity, raw);
            let decoder = operation::WindowObserved { context, exceeded };
            if let Some(work) = work {
                Box::new(zstd::stream::zio::Reader::new(
                    input,
                    PaidDecoder { decoder, work },
                ))
            } else {
                Box::new(zstd::stream::zio::Reader::new(input, decoder))
            }
        } else {
            Box::new(zstd::stream::read::Decoder::with_context(
                BufReader::with_capacity(capacity, raw),
                context,
            ))
        }
    } else {
        Box::new(raw)
    };
    let mut reader = CheckedReader {
        reader,
        blake3: blake3::Hasher::new(),
        sha256: Sha256::new(),
        count: 0,
        limit: max_decoded_bytes,
        failed: false,
        work,
    };
    let value = consume(&mut reader)?;
    if reader.failed || reader.read(&mut [0])? != 0 {
        return Err(invalid("blob consumer did not finish a valid stream"));
    }
    if expected_len.is_some_and(|length| length != reader.count as u64) {
        return Err(invalid("compressed blob decoded length mismatch"));
    }
    let actual = match algorithm {
        HashAlgorithm::Blake3 => reader.blake3.finalize().to_hex().to_string(),
        HashAlgorithm::Sha256 => hex::encode(reader.sha256.finalize()),
    };
    if actual != expected_hash {
        return Err(WorldError::BlobHashMismatch {
            expected: expected_hash.to_string(),
            actual,
        });
    }
    Ok((
        value,
        BlobReadReceipt {
            decoded_bytes: reader.count,
            content_hash: actual,
        },
    ))
}

struct CheckedReader<'a, 'budget> {
    reader: Box<dyn Read + 'a>,
    blake3: blake3::Hasher,
    sha256: Sha256,
    count: usize,
    limit: usize,
    failed: bool,
    work: Option<&'a VerifyWork<'budget>>,
}
impl Read for CheckedReader<'_, '_> {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        if self.failed {
            return Err(std::io::Error::other("blob stream already failed"));
        }
        let length = self.reader.read(bytes).inspect_err(|error| {
            self.failed = error.kind() != std::io::ErrorKind::Interrupted;
        })?;
        self.count = self
            .count
            .checked_add(length)
            .filter(|count| *count <= self.limit)
            .ok_or_else(|| {
                self.failed = true;
                std::io::Error::other("ResourceLimited: decoded blob exceeds budget")
            })?;
        if let Some(work) = self.work {
            work.pay(length).inspect_err(|_| self.failed = true)?;
        }
        self.blake3.update(&bytes[..length]);
        self.sha256.update(&bytes[..length]);
        Ok(length)
    }
}

fn invalid(reason: &str) -> WorldError {
    WorldError::DistributedValidationFailed {
        reason: reason.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn provisional_consumer_result_requires_eof_hash_and_unignored_io() {
        use std::sync::{Arc, atomic::AtomicUsize, atomic::Ordering};
        struct Provisional(Arc<AtomicUsize>);
        impl Drop for Provisional {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        let bytes = vec![42; 100];
        let hash = crate::blake3_hex(&bytes);
        let drops = Arc::new(AtomicUsize::new(0));
        for (maximum, expected, consume_all) in [
            (100, hash.clone(), false),
            (99, hash.clone(), true),
            (100, "00".repeat(32), true),
        ] {
            let before = drops.load(Ordering::SeqCst);
            let result = decode_local_blob_with(
                HashAlgorithm::Blake3,
                &expected,
                bytes.as_slice(),
                maximum,
                Some(23),
                |reader| {
                    if consume_all {
                        // Deliberately swallow an over-budget read error.
                        let _ = std::io::copy(reader, &mut std::io::sink());
                    }
                    Ok(Provisional(drops.clone()))
                },
            );
            assert!(result.is_err());
            assert_eq!(drops.load(Ordering::SeqCst), before + 1);
        }
        struct LateError(std::io::Cursor<Vec<u8>>);
        impl Read for LateError {
            fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
                match self.0.read(out)? {
                    0 => Err(std::io::Error::other("late source error")),
                    n => Ok(n),
                }
            }
        }
        assert!(
            decode_local_blob_with(
                HashAlgorithm::Blake3,
                &hash,
                LateError(std::io::Cursor::new(bytes)),
                100,
                Some(23),
                |reader| {
                    let _ = std::io::copy(reader, &mut std::io::sink());
                    Ok(Provisional(drops.clone()))
                },
            )
            .is_err()
        );
        assert_eq!(drops.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn bounded_consumer_preserves_legacy_level3_and_enforces_window_limit() {
        let hash = "0f227458a96cb2b18610d9624d5750390613bf9e84107e46ff48902b5b31be88";
        let mut encoded = b"O7CBLOB1".to_vec();
        encoded.extend_from_slice(&65536u64.to_le_bytes());
        encoded.extend_from_slice(hash.as_bytes());
        encoded.extend_from_slice(include_bytes!(
            "../tests/fixtures/zstd-0.13.3-level3-stream.zst"
        ));
        for (log, accepted) in [(23, true), (10, false)] {
            let result = decode_local_blob_with(
                HashAlgorithm::Blake3,
                hash,
                encoded.as_slice(),
                65536,
                Some(log),
                |reader| std::io::copy(reader, &mut std::io::sink()),
            );
            assert_eq!(result.is_ok(), accepted);
            if let Ok((count, receipt)) = result {
                assert_eq!(count, 65536);
                assert_eq!(receipt.decoded_bytes, 65536);
            }
        }
    }

    #[test]
    fn verifies_raw_and_compressed_and_enforces_exact_budget() {
        let bytes = vec![b'a'; 4096];
        let hash = crate::blake3_hex(&bytes);
        let mut encoded = b"O7CBLOB1".to_vec();
        encoded.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        encoded.extend_from_slice(hash.as_bytes());
        encoded.extend(zstd::stream::encode_all(bytes.as_slice(), 3).unwrap());
        for input in [bytes.clone(), encoded] {
            let mut output = Vec::new();
            assert_eq!(
                decode_local_blob_into(
                    HashAlgorithm::Blake3,
                    &hash,
                    input.as_slice(),
                    &mut output,
                    bytes.len()
                )
                .unwrap()
                .decoded_bytes,
                bytes.len()
            );
            assert_eq!(output, bytes);
            assert!(
                decode_local_blob_into(
                    HashAlgorithm::Blake3,
                    &hash,
                    input.as_slice(),
                    std::io::sink(),
                    bytes.len() - 1
                )
                .is_err()
            );
        }
    }
    #[test]
    fn rejects_truncation_and_wrong_hash() {
        let hash = crate::blake3_hex(b"hello");
        assert!(
            decode_local_blob_into(
                HashAlgorithm::Blake3,
                &hash,
                &b"hell"[..],
                std::io::sink(),
                10
            )
            .is_err()
        );
        assert!(
            decode_local_blob_into(
                HashAlgorithm::Blake3,
                &hash,
                &b"O7CBLOB1"[..],
                std::io::sink(),
                10
            )
            .is_err()
        );
    }
}

pub(crate) const ONLINE_WINDOW_LOG: u32 = 16;
fn decoder_input_capacity(window: Option<u32>) -> usize {
    if window.is_some() {
        ONLINE_IO_BYTES
    } else {
        zstd::zstd_safe::DCtx::in_size()
    }
}

#[cfg(test)]
mod budget_tests {
    use super::*;
    use crate::BlobStore;
    #[test]
    fn recovery_decoder_and_concurrent_index_fit_reserved_workspace() {
        let bytes = vec![b'r'; 9 << 20];
        let hash = crate::blake3_hex(&bytes);
        let mut encoder = zstd::stream::Encoder::new(Vec::new(), 3).unwrap();
        encoder.window_log(23).unwrap();
        encoder.write_all(&bytes).unwrap();
        let mut wire = b"O7CBLOB1".to_vec();
        wire.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        wire.extend_from_slice(hash.as_bytes());
        wire.extend_from_slice(&encoder.finish().unwrap());
        drop(bytes);
        let mut context = Some(zstd::zstd_safe::DCtx::create());
        decode_with_context(
            HashAlgorithm::Blake3,
            &hash,
            wire.as_slice(),
            9 << 20,
            Some(23),
            &mut context,
            |reader| std::io::copy(reader, &mut std::io::sink()),
        )
        .unwrap();
        let native = context.unwrap().sizeof();
        assert!(native > 8 << 20, "exercise the full legacy decoder window");
        // Old manifest vector, old receipts map and new index coexist. The
        // permanent index owns its separate 2MiB Ordinary reservation. This
        // conservative 4MiB additionally covers all bounded metadata, paths,
        // pin parsing, the 8KiB decoder input/copy buffers and native scratch.
        let peak = native + (4 << 20);
        eprintln!("recovery_native={native} scratch_with_metadata={peak}");
        assert!(peak <= crate::verified_retention::PREPARATION_BYTES);
    }
    #[test]
    fn actual_read_decoder_and_output_fit_the_complete_online_stream_budget() {
        let mut encoder = zstd::stream::Encoder::new(Vec::new(), 3).unwrap();
        encoder.window_log(ONLINE_WINDOW_LOG).unwrap();
        let raw = vec![41; 1024 * 1024];
        encoder.write_all(&raw).unwrap();
        let hash = blake3::hash(&raw).to_hex().to_string();
        let mut wire = b"O7CBLOB1".to_vec();
        wire.extend_from_slice(&(raw.len() as u64).to_le_bytes());
        wire.extend_from_slice(hash.as_bytes());
        wire.extend(encoder.finish().unwrap());
        let mut context = Some(zstd::zstd_safe::DCtx::create());
        decode_with_context(
            HashAlgorithm::Blake3,
            &hash,
            wire.as_slice(),
            raw.len(),
            Some(ONLINE_WINDOW_LOG),
            &mut context,
            |reader| {
                let mut output = [0; 64 * 1024];
                while reader.read(&mut output)? != 0 {}
                Ok(())
            },
        )
        .unwrap();
        let native = context.unwrap().sizeof();
        assert!(native > 1 << ONLINE_WINDOW_LOG);
        // Live output + 8KiB input + 64KiB for lease, hash, paths and small allocations.
        let total = native + decoder_input_capacity(Some(ONLINE_WINDOW_LOG)) + 128 * 1024;
        eprintln!("read_native={native} total_with_output_and_metadata={total}");
        assert!(total <= 512 * 1024);
    }
    #[test]
    fn actual_put_decoder_fits_complete_online_stream_budget() {
        struct TempDir(std::path::PathBuf);
        impl TempDir {
            fn new(prefix: &str) -> Self {
                static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
                let id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Self(std::env::temp_dir().join(format!("{prefix}-{}-{id}", std::process::id())))
            }
        }
        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let root = TempDir::new("o7-decoder-budget");
        let store = crate::LocalCasStore::new(&root.0);
        let bytes: Vec<u8> = (0..1048576)
            .map(|i| ((i * 37 + i / 32768) % 251) as u8)
            .collect();
        let hash = store.put_bytes(&bytes).unwrap();
        drop(bytes);
        let mut context = Some(zstd::zstd_safe::DCtx::create());
        let initial_context = context.as_ref().unwrap().sizeof();
        let (_, receipt) = decode_with_context(
            HashAlgorithm::Blake3,
            &hash,
            std::fs::File::open(store.blob_path(&hash).unwrap()).unwrap(),
            1048576,
            Some(ONLINE_WINDOW_LOG),
            &mut context,
            |reader| std::io::copy(reader, &mut std::io::sink()).map(|_| ()),
        )
        .unwrap();
        assert_eq!(receipt.decoded_bytes, 1048576);
        let native = context.unwrap().sizeof();
        // One unknown-size large frame retains its native workspace through EOF.
        // C same-version per-block peak/EOF comparison corroborates this oracle.
        assert!(native > initial_context + (1 << ONLINE_WINDOW_LOG));
        let input = decoder_input_capacity(Some(ONLINE_WINDOW_LOG));
        // Includes the 8KiB copy buffer and 56KiB allowance for writer/hash,
        // prefix, paths, proof and small allocations; inbound chunk must be gone.
        let total = native + input + 64 * 1024;
        eprintln!("native={native} input={input} total_with_scratch={total}");
        assert!(
            total <= 512 * 1024,
            "decoder stream peak {total} exceeds 512KiB"
        );
    }
}
