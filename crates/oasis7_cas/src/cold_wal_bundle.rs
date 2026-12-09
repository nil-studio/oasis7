//! Local sealed WAL compression and verified CAS publication. The caller owns
//! validation of WAL framing, scope, sealed status, roots and retirement.
use crate::{
    HashAlgorithm, LocalCasStore, WorldError,
    archive_manifest::{
        ArchiveBundleV1, MAX_COLD_BUNDLE_BYTES, MAX_RAW_WAL_BYTES, PIN_AND_PATH_SCRATCH_BYTES,
        WalOriginalV1,
    },
    bao_stream::{BAO_CHUNK_BYTES, BaoVerifiedStreamWriter, leaf_hash, parent_hash},
    decode_local_blob_with,
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use std::{
    collections::BTreeSet,
    fs::{File, OpenOptions},
    io::{self, Cursor, Read, Seek, SeekFrom, Write},
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

const WINDOW_LOG: u32 = 23;
type ProofTree = Vec<Vec<[u8; 32]>>;

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = crate::remove_local_file(&self.0);
    }
}

/// The source must already be authenticated as a sealed WAL segment by the
/// caller. This copies exactly the declared original, never removes it, and
/// returns only after the compressed CID is durably published and pinned.
pub fn seal_wal_segment_to_cas(
    store: &LocalCasStore,
    scope: &str,
    original: WalOriginalV1,
    mut source: impl Read,
) -> Result<ArchiveBundleV1, WorldError> {
    if !cfg!(any(unix, windows))
        || store.hash_algorithm() != HashAlgorithm::Blake3
        || original.byte_len == 0
        || original.byte_len > MAX_RAW_WAL_BYTES
    {
        return Err(invalid("unsupported archive store or original bound").into());
    }
    crate::pin_store::check_public_pin_scope(scope)?;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
    let prefix = format!(".cold-wal-{}-{sequence}", std::process::id());
    let path = store.root().join(format!("{prefix}.zst"));
    #[cfg(windows)]
    crate::windows_local::validate_path(&path)?;
    store.ensure_dirs()?;
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        crate::windows_local::options(&mut options);
        options.share_mode(0);
    }
    let opened = options.open(&path)?;
    let _scratch = Scratch(path);
    // Windows cannot remove a staging file with this share mode until it closes.
    let mut file = opened;
    #[cfg(windows)]
    crate::windows_local::identity(&file)?;
    let mut buffer = vec![0; BAO_CHUNK_BYTES];
    let mut original_hash = blake3::Hasher::new();
    let mut remaining = original.byte_len as usize;
    let mut encoder = zstd::stream::Encoder::new(&mut file, 3)?;
    encoder.window_log(WINDOW_LOG)?;
    while remaining > 0 {
        let length = remaining.min(buffer.len());
        source.read_exact(&mut buffer[..length])?;
        original_hash.update(&buffer[..length]);
        encoder.write_all(&buffer[..length])?;
        remaining -= length;
    }
    if source.read(&mut [0])? != 0 || original_hash.finalize().as_bytes() != &original.hash {
        return Err(invalid("sealed WAL original identity mismatch").into());
    }
    encoder.finish()?;

    let compressed_len = u32::try_from(file.metadata()?.len())
        .map_err(|_| invalid("cold bundle length overflow"))?;
    if compressed_len == 0 || compressed_len > MAX_COLD_BUNDLE_BYTES {
        return Err(invalid("cold bundle exceeds bound").into());
    }
    let (cid, tree) = proof_tree(&mut file, compressed_len, &mut buffer)?;
    let root = tree.last().unwrap()[0];
    let mut writer = BaoVerifiedStreamWriter::new(
        store.root().join(format!("{prefix}.verified")),
        cid,
        root,
        u64::from(compressed_len),
    )?;
    file.seek(SeekFrom::Start(0))?;
    let mut remaining = compressed_len as usize;
    let mut index = 0usize;
    while remaining > 0 {
        let length = remaining.min(buffer.len());
        file.read_exact(&mut buffer[..length])?;
        let mut siblings = Vec::with_capacity(tree.len() - 1);
        let mut node = index;
        for level in tree.iter().take(tree.len() - 1) {
            siblings.push(level[node ^ 1]);
            node >>= 1;
        }
        writer.push_chunk(&buffer[..length], &siblings)?;
        remaining -= length;
        index += 1;
    }
    let published = writer.publish(store, scope)?;
    Ok(ArchiveBundleV1 {
        cid: published.cid(),
        compressed_len: published.byte_len(),
        original,
    })
}

/// Retain only bounded chunk hashes, not the compressed segment. The padding
/// is private to this publication proof; the independent BLAKE3 CID is the
/// persistent identity, not this temporary proof tree.
fn proof_tree(
    file: &mut File,
    length: u32,
    buffer: &mut [u8],
) -> io::Result<([u8; 32], ProofTree)> {
    file.seek(SeekFrom::Start(0))?;
    let chunks = (length as usize).div_ceil(buffer.len());
    let mut leaves = Vec::with_capacity(chunks.next_power_of_two());
    let mut hash = blake3::Hasher::new();
    let mut remaining = length as usize;
    while remaining > 0 {
        let size = remaining.min(buffer.len());
        file.read_exact(&mut buffer[..size])?;
        hash.update(&buffer[..size]);
        leaves.push(leaf_hash(leaves.len() as u64, &buffer[..size]));
        remaining -= size;
    }
    leaves.resize(chunks.next_power_of_two(), [0; 32]);
    let mut tree = vec![leaves];
    while tree.last().unwrap().len() > 1 {
        let parent = tree
            .last()
            .unwrap()
            .chunks_exact(2)
            .map(|pair| parent_hash(pair[0], pair[1]))
            .collect();
        tree.push(parent);
    }
    Ok((*hash.finalize().as_bytes(), tree))
}

/// Both the compressed CAS CID and the original WAL bytes must verify before
/// returning the consumer's provisional result. The consumer must exhaust the
/// reader and must not publish externally visible effects before success.
/// Each zstd decoder is configured for an at-most 8 MiB history window.
pub fn stream_cold_wal_bundle<T>(
    store: &LocalCasStore,
    bundle: ArchiveBundleV1,
    consume: impl FnOnce(&mut dyn Read) -> io::Result<T>,
) -> Result<T, WorldError> {
    bundle.validate()?;
    if store.hash_algorithm() != HashAlgorithm::Blake3 {
        return Err(invalid("archive requires BLAKE3 CAS").into());
    }
    let cid = hex::encode(bundle.cid);
    let file = crate::store::open_existing_blob(&store.blob_path(&cid)?)?.ok_or_else(|| {
        WorldError::BlobNotFound {
            content_hash: cid.clone(),
        }
    })?;
    decode_cold_bundle(bundle, &cid, file, consume)
}

/// Reopen a bundle selected by an authenticated archive manifest. Only its
/// actual scoped pin admits the physical file. The decoder budget remains
/// live through the consumer and final verification of both digests. The
/// physical input and one EOF probe are charged before reading the file.
/// The consumer's state stays provisional until this returns successfully.
// dark: #8601
pub fn stream_retained_cold_wal_bundle<T>(
    store: &LocalCasStore,
    scope: &str,
    bundle: ArchiveBundleV1,
    memory: &MemoryBudget,
    physical_bytes: &mut u64,
    consume: impl FnOnce(&mut dyn Read) -> io::Result<T>,
) -> Result<T, WorldError> {
    bundle.validate()?;
    store.check_archive_store(scope)?;
    let reserve = |bytes| {
        memory
            .reserve(bytes, MemoryClass::Ordinary)
            .map_err(|_| invalid("cold WAL decoder memory budget"))
    };
    let _scratch = reserve(PIN_AND_PATH_SCRATCH_BYTES)?;
    let _decoder = reserve(crate::verified_retention::PREPARATION_BYTES)?;
    let cid = hex::encode(bundle.cid);
    let mut file = {
        let _retention = store.lock_retention()?;
        store.verify_pin_scope_shard_unlocked(scope, &cid, &BTreeSet::from([cid.clone()]))?;
        crate::store::open_existing_blob(&store.blob_path(&cid)?)?.ok_or_else(|| {
            WorldError::BlobNotFound {
                content_hash: cid.clone(),
            }
        })?
    };
    let logical_len = u64::from(bundle.compressed_len);
    let physical_len = file.metadata()?.len();
    let maximum = (crate::COMPRESSED_BLOB_HEADER_LEN
        + zstd::zstd_safe::compress_bound(bundle.compressed_len as usize)) as u64;
    let mut prefix = [0; 8];
    if !(prefix.len() as u64..=maximum).contains(&physical_len) {
        return Err(invalid("cold WAL physical length").into());
    }
    *physical_bytes = physical_bytes
        .checked_sub(physical_len + 1)
        .ok_or_else(|| invalid("cold WAL physical read budget"))?;
    file.read_exact(&mut prefix)?;
    let _legacy = if &prefix == crate::COMPRESSED_BLOB_MAGIC {
        if physical_len <= crate::COMPRESSED_BLOB_HEADER_LEN as u64 {
            return Err(invalid("cold WAL physical length").into());
        }
        Some(reserve(crate::verified_retention::PREPARATION_BYTES)?)
    } else {
        if physical_len != logical_len {
            return Err(invalid("cold WAL physical length").into());
        }
        None
    };
    // Use the same prefix that admitted the optional codec. Bound the file
    // handle even if another process changes its length after qualification.
    let mut bounded = (&mut file).take(physical_len - prefix.len() as u64);
    let value = decode_cold_bundle(
        bundle,
        &cid,
        Cursor::new(prefix).chain(&mut bounded),
        consume,
    )?;
    if bounded.limit() != 0 || file.read(&mut [0])? != 0 {
        return Err(invalid("cold WAL physical length changed").into());
    }
    Ok(value)
}

fn decode_cold_bundle<T>(
    bundle: ArchiveBundleV1,
    cid: &str,
    input: impl Read,
    consume: impl FnOnce(&mut dyn Read) -> io::Result<T>,
) -> Result<T, WorldError> {
    let original_hash = hex::encode(bundle.original.hash);
    // Reuse the exact existing verified codec for the logical compressed
    // bundle and for its original bytes (O7CBLOB1 framing supplied in memory).
    let mut header = [0u8; 80];
    header[..8].copy_from_slice(b"O7CBLOB1");
    header[8..16].copy_from_slice(&u64::from(bundle.original.byte_len).to_le_bytes());
    header[16..].copy_from_slice(original_hash.as_bytes());
    let (value, receipt) = decode_local_blob_with(
        HashAlgorithm::Blake3,
        cid,
        input,
        bundle.compressed_len as usize,
        Some(WINDOW_LOG),
        |reader| {
            let (value, receipt) = decode_local_blob_with(
                HashAlgorithm::Blake3,
                &original_hash,
                Cursor::new(header).chain(reader),
                bundle.original.byte_len as usize,
                Some(WINDOW_LOG),
                consume,
            )
            .map_err(|error| io::Error::other(format!("{error:?}")))?;
            if receipt.decoded_bytes != bundle.original.byte_len as usize {
                return Err(invalid("cold WAL original length mismatch"));
            }
            Ok(value)
        },
    )?;
    if receipt.decoded_bytes != bundle.compressed_len as usize {
        return Err(invalid("cold bundle compressed length mismatch").into());
    }
    Ok(value)
}

#[cfg(all(test, any(unix, windows)))]
mod tests {
    use super::*;
    use std::fs;

    fn store() -> LocalCasStore {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        LocalCasStore::new(std::env::temp_dir().join(format!(
            "o7-cold-wal-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )))
    }

    fn assert_staging_clean(store: &LocalCasStore) {
        assert!(fs::read_dir(store.root()).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".cold-wal-")
        }));
    }

    fn original(bytes: &[u8]) -> WalOriginalV1 {
        WalOriginalV1 {
            byte_len: bytes.len() as u32,
            hash: *blake3::hash(bytes).as_bytes(),
        }
    }

    #[test]
    fn cold_bundle_roundtrip_pin_retry_and_physical_corruption() {
        let store = store();
        // Incompressible data exercises multiple chunks and odd-tree padding.
        let mut state = 17u64;
        let bytes: Vec<u8> = (0..BAO_CHUNK_BYTES * 2 + 73)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state as u8
            })
            .collect();
        let bundle =
            seal_wal_segment_to_cas(&store, "archive", original(&bytes), bytes.as_slice()).unwrap();
        assert_eq!(
            seal_wal_segment_to_cas(&store, "archive", original(&bytes), bytes.as_slice()).unwrap(),
            bundle
        );
        assert!(bundle.compressed_len as usize > BAO_CHUNK_BYTES * 2);
        assert_staging_clean(&store);
        let cid = hex::encode(bundle.cid);
        assert!(store.is_effectively_pinned(&cid).unwrap());
        store.prune_orphan_blobs().unwrap();
        let reopened = LocalCasStore::new(store.root());
        let restored = stream_cold_wal_bundle(&reopened, bundle, |reader| {
            let mut out = Vec::new();
            reader.read_to_end(&mut out)?;
            Ok(out)
        })
        .unwrap();
        assert_eq!(restored, bytes);
        assert!(stream_cold_wal_bundle(&reopened, bundle, |_| Ok(())).is_err());
        let mut wrong = bundle;
        wrong.original.hash[0] ^= 1;
        assert!(
            stream_cold_wal_bundle(&reopened, wrong, |r| io::copy(r, &mut io::sink())).is_err()
        );
        let path = store.blob_path(&cid).unwrap();
        let mut corrupt = fs::read(&path).unwrap();
        corrupt[0] ^= 1;
        fs::write(path, corrupt).unwrap();
        assert!(
            stream_cold_wal_bundle(&reopened, bundle, |r| io::copy(r, &mut io::sink())).is_err()
        );
        fs::remove_dir_all(store.root()).unwrap();
    }

    #[test]
    fn cold_bundle_scratch_uses_native_sharing_contract() {
        struct CheckExclusive<'a> {
            root: &'a std::path::Path,
            bytes: &'a [u8],
            checked: bool,
        }

        impl Read for CheckExclusive<'_> {
            fn read(&mut self, destination: &mut [u8]) -> io::Result<usize> {
                if !self.checked {
                    let scratch = fs::read_dir(self.root)?
                        .map(|entry| entry.unwrap().path())
                        .find(|path| path.extension().is_some_and(|extension| extension == "zst"))
                        .expect("physical cold bundle scratch");
                    let second = OpenOptions::new().write(true).open(scratch);
                    if cfg!(windows) {
                        assert_eq!(second.unwrap_err().raw_os_error(), Some(32));
                    } else {
                        assert!(second.unwrap().metadata()?.is_file());
                    }
                    self.checked = true;
                }
                self.bytes.read(destination)
            }
        }

        let store = store();
        let bytes = b"indivisible cold WAL scratch";
        seal_wal_segment_to_cas(
            &store,
            "archive",
            original(bytes),
            CheckExclusive {
                root: store.root(),
                bytes,
                checked: false,
            },
        )
        .unwrap();
        assert_staging_clean(&store);
        fs::remove_dir_all(store.root()).unwrap();
    }

    #[test]
    fn retained_cold_bundle_requires_same_scope_and_prepaid_native_decoders() {
        let store = store();
        let bytes = b"original WAL contents retained in the archive";
        let bundle =
            seal_wal_segment_to_cas(&store, "archive", original(bytes), bytes.as_slice()).unwrap();
        store.prune_orphan_blobs().unwrap();
        let reopened = LocalCasStore::new(store.root());
        let decoder = crate::verified_retention::PREPARATION_BYTES;
        let ordinary = PIN_AND_PATH_SCRATCH_BYTES + decoder;
        let short = MemoryBudget::new(ordinary - 1, 0).unwrap();
        let exact = MemoryBudget::new(ordinary, 0).unwrap();

        for (scope, memory) in [("other-archive", &exact), ("archive", &short)] {
            let mut budget = u64::MAX;
            assert!(
                stream_retained_cold_wal_bundle(
                    &reopened,
                    scope,
                    bundle,
                    memory,
                    &mut budget,
                    |_| -> io::Result<()> { panic!("unqualified consumer") }
                )
                .is_err()
            );
            assert_eq!(memory.used(), 0);
            assert_eq!(budget, u64::MAX);
        }
        let read = |reader: &mut dyn Read| {
            let mut recovered = Vec::new();
            reader.read_to_end(&mut recovered)?;
            Ok(recovered)
        };
        let raw_len = u64::from(bundle.compressed_len);
        let mut short_read = raw_len;
        assert!(
            stream_retained_cold_wal_bundle(
                &reopened,
                "archive",
                bundle,
                &exact,
                &mut short_read,
                |_| -> io::Result<()> { panic!("unfunded physical read") }
            )
            .is_err()
        );
        assert_eq!(short_read, raw_len);
        let mut raw_budget = raw_len + 1;
        assert_eq!(
            stream_retained_cold_wal_bundle(
                &reopened,
                "archive",
                bundle,
                &exact,
                &mut raw_budget,
                read
            )
            .unwrap(),
            bytes
        );
        assert_eq!(raw_budget, 0);
        assert_eq!(exact.used(), 0);

        // An old store may wrap the retained zstd bundle in its own blob
        // codec. The blob CID still identifies the exact original bundle.
        let cid = hex::encode(bundle.cid);
        let path = reopened.blob_path(&cid).unwrap();
        let raw = fs::read(&path).unwrap();
        let mut legacy = crate::COMPRESSED_BLOB_MAGIC.to_vec();
        legacy.extend_from_slice(&(raw.len() as u64).to_le_bytes());
        legacy.extend_from_slice(cid.as_bytes());
        legacy.extend_from_slice(&zstd::stream::encode_all(raw.as_slice(), 3).unwrap());
        fs::write(&path, &legacy).unwrap();
        let wrapped_len = legacy.len() as u64;
        assert!(
            stream_retained_cold_wal_bundle(
                &reopened,
                "archive",
                bundle,
                &exact,
                &mut (wrapped_len + 1),
                |_| -> io::Result<()> { panic!("unfunded outer decoder") }
            )
            .is_err()
        );
        assert_eq!(exact.used(), 0);
        let double = MemoryBudget::new(ordinary + decoder, 0).unwrap();
        let mut wrapped_budget = wrapped_len + 1;
        assert_eq!(
            stream_retained_cold_wal_bundle(
                &reopened,
                "archive",
                bundle,
                &double,
                &mut wrapped_budget,
                read
            )
            .unwrap(),
            bytes
        );
        assert_eq!(wrapped_budget, 0);
        // The outer codec can skip a frame without producing any logical
        // bytes. A file exceeding the native encoder bound must fail before
        // the consumer, even when its logical CID and pin remain correct.
        legacy.extend_from_slice(&0x184D2A50u32.to_le_bytes());
        legacy.extend_from_slice(&4096u32.to_le_bytes());
        legacy.extend_from_slice(&[0; 4096]);
        fs::write(path, legacy).unwrap();
        let mut excess_budget = u64::MAX;
        assert!(
            stream_retained_cold_wal_bundle(
                &reopened,
                "archive",
                bundle,
                &double,
                &mut excess_budget,
                |_| -> io::Result<()> { panic!("overlong wrapped file") }
            )
            .is_err()
        );
        assert_eq!(excess_budget, u64::MAX);
        assert_eq!(double.used(), 0);
        fs::remove_dir_all(store.root()).unwrap();
    }

    #[test]
    fn compressible_source_and_invalid_original_bounds() {
        let store = store();
        let bytes = vec![7; 1024 * 1024];
        let mut wrong = original(&bytes);
        wrong.hash[0] ^= 1;
        assert!(seal_wal_segment_to_cas(&store, "archive", wrong, bytes.as_slice()).is_err());
        assert!(seal_wal_segment_to_cas(&store, "archive", original(&bytes), &bytes[..9]).is_err());
        let mut wrong = original(&bytes);
        wrong.byte_len -= 1;
        assert!(seal_wal_segment_to_cas(&store, "archive", wrong, bytes.as_slice()).is_err());
        wrong.byte_len = MAX_RAW_WAL_BYTES + 1;
        assert!(seal_wal_segment_to_cas(&store, "archive", wrong, bytes.as_slice()).is_err());
        assert!(store.list_effective_pins().unwrap().is_empty());
        assert_staging_clean(&store);
        let bundle =
            seal_wal_segment_to_cas(&store, "archive", original(&bytes), bytes.as_slice()).unwrap();
        assert!(bundle.compressed_len < 4096);
        assert_eq!(
            stream_cold_wal_bundle(&store, bundle, |reader| io::copy(reader, &mut io::sink()))
                .unwrap(),
            bytes.len() as u64
        );
        fs::remove_dir_all(store.root()).unwrap();
    }
}
