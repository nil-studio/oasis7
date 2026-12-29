//! O7 chunk-proof v1 (not standard Bao wire), with independent BLAKE3 CID.
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};
use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

pub const BAO_CHUNK_BYTES: usize = 262_144;
// Qualified online decoder + bounded paths, CID, pin JSON and scratch.
const PAID_PUBLISH_BYTES: usize = 512 * 1024;
const PAID_PIN_PROBE_BYTES: u64 = 67 + 128 + 1;
const PAID_PIN_JSON_BYTES: u64 =
    (br#"{"pins":[""]}"#.len() + crate::COMPRESSED_BLOB_HASH_HEX_LEN) as u64;

/// Caller-owned admission for one already-staged CAS publication.
/// Physical bytes cover existing blob and pin input, not staging or OS
/// writeback. Work polls cancellation; it must not re-enter this store.
#[doc(hidden)]
pub struct PaidPublishBudget<'a> {
    pub memory: &'a MemoryBudget,
    pub physical_bytes: &'a mut u64,
    pub charge_work: &'a mut dyn FnMut(u64, u64) -> io::Result<()>,
}
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid CAS stream")
}

fn paid_receipt_bytes(root: &Path, scope: &str) -> io::Result<usize> {
    root.as_os_str()
        .len()
        .checked_add(scope.len())
        .and_then(|bytes| bytes.checked_add(std::mem::size_of::<ReservedValue<PublishedBlob>>()))
        .ok_or_else(invalid)
}

/// Pre-admit the uninterruptible tail: durable singleton pin, namespace
/// publication/barrier and (if needed) new-pin cleanup under the same lock.
fn paid_durable_work(pin: &Path, stage: &Path, blob: &Path) -> io::Result<(u64, u64)> {
    // unique_atomic_temp_path: extension includes u32 PID, u128 time, u64 sequence.
    const TEMP_SUFFIX: usize = ".tmp---".len() + 10 + 39 + 20;
    // Same accounting model as verified lease save: temp generation/open
    // retries, path traversals and ordered durability. Include leaf-to-root
    // mkdir/sync/rollback, a link, blob directory sync and JSON encode/write.
    let checked = |v: Option<u64>| v.ok_or_else(invalid);
    let attempts = crate::ATOMIC_TEMP_CREATE_ATTEMPTS as u64;
    let width = pin
        .as_os_str()
        .len()
        .checked_add(TEMP_SUFFIX)
        .ok_or_else(invalid)?
        .max(stage.as_os_str().len())
        .max(blob.as_os_str().len()) as u64;
    let depth = [pin, stage, blob]
        .into_iter()
        .map(|path| path.components().count() as u64)
        .max()
        .ok_or_else(invalid)?;
    let ancestors = checked(depth.checked_mul(3))?;
    // Windows qualifies paths for atomic pin replacement (5), pin barrier
    // (2), link identity + blob barrier (3) and pin cleanup (5); reserve 16.
    let native = if cfg!(windows) { 16 } else { 0 };
    let prefixes = checked(depth.checked_mul(2 * native))?;
    let visits = checked(
        (24 + 8 * native + PAID_PIN_JSON_BYTES + 3 * attempts)
            .checked_add(ancestors)
            .and_then(|n| n.checked_add(prefixes)),
    )?;
    let path_units = checked(
        (16 + 4 * attempts)
            .checked_add(checked(ancestors.checked_mul(3))?)
            .and_then(|n| n.checked_add(prefixes.checked_mul(4)?)),
    )?;
    let bytes = checked(
        path_units
            .checked_mul(width)
            .and_then(|n| n.checked_add(4 * PAID_PIN_JSON_BYTES)),
    )?;
    Ok((visits, bytes))
}
pub fn leaf_hash(index: u64, bytes: &[u8]) -> [u8; 32] {
    let mut hash = blake3::Hasher::new_derive_key("oasis7.cas.chunk.v1");
    hash.update(&index.to_le_bytes());
    hash.update(&(bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
    *hash.finalize().as_bytes()
}
pub fn parent_hash(left: [u8; 32], right: [u8; 32]) -> [u8; 32] {
    let mut hash = blake3::Hasher::new_derive_key("oasis7.cas.parent.v1");
    hash.update(&left);
    hash.update(&right);
    *hash.finalize().as_bytes()
}
/// Minted only after full CID validation and durable publication under a pin.
#[derive(Debug)]
pub struct PublishedBlob {
    cid: [u8; 32],
    byte_len: u32,
    root: PathBuf,
    scope: String,
}
/// Crate-only proof keeps GC and every CAS writer excluded until pinning.
pub(super) struct ExistingBlob<'a> {
    store: &'a crate::LocalCasStore,
    _guard: crate::CasRetentionGuard,
    cid: [u8; 32],
    byte_len: u32,
}
impl ExistingBlob<'_> {
    pub(super) fn pin(self, scope: &str) -> Result<PublishedBlob, crate::WorldError> {
        durable_pin(self.store, &hex::encode(self.cid), scope)?;
        Ok(PublishedBlob {
            cid: self.cid,
            byte_len: self.byte_len,
            root: self.store.root().to_path_buf(),
            scope: scope.to_owned(),
        })
    }
}
impl PublishedBlob {
    pub fn cid(&self) -> [u8; 32] {
        self.cid
    }
    pub fn byte_len(&self) -> u32 {
        self.byte_len
    }
    pub fn belongs_to(&self, store: &crate::LocalCasStore, scope: &str) -> bool {
        self.root == store.root() && self.scope == scope
    }
}
/// Owns a private staging file. No object is published before full CID verification.
pub struct BaoVerifiedStreamWriter {
    file: File,
    path: PathBuf,
    cid: [u8; 32],
    root: [u8; 32],
    length: u64,
    received: u64,
    hash: blake3::Hasher,
    failed: bool,
}
impl BaoVerifiedStreamWriter {
    /// Atomically links verified raw bytes into the existing CAS namespace.
    /// Publishes a private staging pin under the same retention transaction.
    pub fn publish(
        &mut self,
        store: &crate::LocalCasStore,
        pin_scope: &str,
    ) -> Result<PublishedBlob, oasis7_proto::world_error::WorldError> {
        crate::pin_store::check_public_pin_scope(pin_scope)?;
        self.publish_controlled(store, pin_scope)
    }
    // Only Publication may bypass the public reserved-scope guard after checking
    // its real ticket, retained Ordinary phase and original store.
    pub(super) fn publish_controlled(
        &mut self,
        store: &crate::LocalCasStore,
        pin_scope: &str,
    ) -> Result<PublishedBlob, oasis7_proto::world_error::WorldError> {
        self.publish_namespace(store, pin_scope, None)
    }

    /// Dark: bounded publication of an already-verified private staging file.
    /// Existing objects must be proved inside the retention transaction before
    /// touching the pin. A durability or cleanup error after admission gives
    /// no receipt, not proof that the object or pin update was undone.
    #[doc(hidden)]
    pub fn publish_paid(
        &mut self,
        store: &crate::LocalCasStore,
        pin_scope: &str,
        budget: PaidPublishBudget<'_>,
    ) -> Result<ReservedValue<PublishedBlob>, crate::WorldError> {
        crate::pin_store::check_public_pin_scope(pin_scope)?;
        let receipt = budget
            .memory
            .reserve(
                paid_receipt_bytes(store.root(), pin_scope)?,
                MemoryClass::Ordinary,
            )
            .map_err(io::Error::other)?;
        self.publish_namespace(store, pin_scope, Some(budget))
            .map(|published| receipt.retain(published))
    }

    fn publish_namespace(
        &mut self,
        store: &crate::LocalCasStore,
        pin_scope: &str,
        budget: Option<PaidPublishBudget<'_>>,
    ) -> Result<PublishedBlob, crate::WorldError> {
        #[cfg(windows)]
        let cid = self.cid;
        self.publish_with_sync(store, pin_scope, budget, |directory| {
            #[cfg(unix)]
            File::open(directory)?.sync_all()?;
            #[cfg(windows)]
            {
                let destination = store
                    .blob_path(&hex::encode(cid))
                    .map_err(|error| io::Error::other(format!("{error:?}")))?;
                crate::windows_local::confirm_namespace(directory, &destination)?;
            }
            #[cfg(not(any(unix, windows)))]
            return Err(io::Error::new(io::ErrorKind::Unsupported, "CAS namespace"));
            Ok(())
        })
    }
    fn publish_with_sync(
        &mut self,
        store: &crate::LocalCasStore,
        pin_scope: &str,
        mut budget: Option<PaidPublishBudget<'_>>,
        mut sync_directory: impl FnMut(&std::path::Path) -> io::Result<()>,
    ) -> Result<PublishedBlob, oasis7_proto::world_error::WorldError> {
        if store.hash_algorithm() != crate::HashAlgorithm::Blake3 {
            return Err(invalid().into());
        }
        let _memory = if let Some(budget) = budget.as_mut() {
            let paths = [self.path.as_path(), store.root()];
            if pin_scope.len() > 255
                || paths
                    .iter()
                    .any(|path| path.as_os_str().len() > 4096 || path.components().count() > 32)
            {
                return Err(invalid().into());
            }
            let memory = budget
                .memory
                .reserve(PAID_PUBLISH_BYTES, MemoryClass::Ordinary)
                .map_err(io::Error::other)?;
            (budget.charge_work)(1 + self.length.div_ceil(64), self.length)?;
            Some(memory)
        } else {
            None
        };
        self.finish()?;
        if let Some(budget) = budget.as_mut() {
            (budget.charge_work)(1, 0)?;
        }
        let _guard = store.acquire_retention_guard()?;
        if let Some(budget) = budget.as_mut() {
            (budget.charge_work)(8, 0)?;
        }
        let cid = blake3::Hash::from(self.cid).to_hex().to_string();
        let destination = store.blob_path(&cid)?;
        let pin_path = store.pin_scope_shard_path(pin_scope, &cid)?;
        let had_pin = match std::fs::symlink_metadata(&pin_path) {
            Ok(_) => true,
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => return Err(error.into()),
        };
        let mut verified_existing = false;
        if let Some(budget) = budget.as_mut() {
            if had_pin {
                // Existing validator reads at most 67 * singleton + 128 + 1.
                *budget.physical_bytes = budget
                    .physical_bytes
                    .checked_sub(PAID_PIN_PROBE_BYTES)
                    .ok_or_else(invalid)?;
                (budget.charge_work)(4, PAID_PIN_PROBE_BYTES)?;
                store.verify_pin_scope_shard_unlocked(
                    pin_scope,
                    &cid,
                    &std::collections::BTreeSet::from([cid.clone()]),
                )?;
            }
            if let Some(file) = crate::store::open_existing_blob(&destination)? {
                crate::local_blob_codec::verify_paid_online_file(
                    &cid,
                    file,
                    self.length as usize,
                    budget.physical_bytes,
                    budget.charge_work,
                )?;
                verified_existing = true;
            }
            let (visits, bytes) = paid_durable_work(&pin_path, &self.path, &destination)?;
            // Last cancellation point before the admitted durable transaction.
            (budget.charge_work)(visits, bytes)?;
        }
        let published: Result<(), oasis7_proto::world_error::WorldError> = (|| {
            durable_pin(store, &cid, pin_scope)?;
            // hard_link is create-if-absent: a concurrent publisher is never overwritten.
            let linked = if verified_existing {
                Ok(())
            } else {
                std::fs::hard_link(&self.path, &destination)
            };
            match linked {
                Ok(()) if verified_existing => Ok(()),
                Ok(()) => {
                    #[cfg(windows)]
                    if crate::windows_local::identity(&self.file)?
                        != crate::windows_local::identity(&crate::windows_local::open_regular(
                            &destination,
                            false,
                        )?)?
                    {
                        return Err(invalid().into());
                    }
                    Ok(())
                }
                Err(error) if budget.is_none() && error.kind() == io::ErrorKind::AlreadyExists => {
                    crate::local_blob_codec::decode_local_blob_with(
                        crate::HashAlgorithm::Blake3,
                        &cid,
                        crate::store::open_existing_blob(&destination)?.ok_or_else(invalid)?,
                        self.length as usize,
                        Some(crate::local_blob_codec::ONLINE_WINDOW_LOG),
                        |reader| std::io::copy(reader, &mut std::io::sink()).map(|_| ()),
                    )
                    .map(|_| ())
                }
                // A late collision on the paid path fails closed; no unmetered retry.
                Err(error) => Err(error.into()),
            }?;
            // An existing entry may be left by an earlier failed directory sync.
            // Both publication paths must establish durability before a receipt.
            sync_directory(&store.blobs_dir)?;
            Ok(())
        })();
        if let Err(error) = published {
            if !had_pin {
                match crate::remove_local_file(&pin_path) {
                    Ok(()) => {
                        #[cfg(unix)]
                        File::open(pin_path.parent().ok_or_else(invalid)?)?.sync_all()?;
                    }
                    Err(cleanup) if cleanup.kind() == io::ErrorKind::NotFound => {}
                    Err(cleanup) => return Err(cleanup.into()),
                }
            }
            return Err(error);
        }
        Ok(PublishedBlob {
            cid: self.cid,
            byte_len: self.length as u32,
            root: store.root().into(),
            scope: pin_scope.into(),
        })
    }
    pub fn new(path: PathBuf, cid: [u8; 32], root: [u8; 32], length: u64) -> io::Result<Self> {
        #[cfg(windows)]
        crate::windows_local::validate_path(&path)?;
        if length == 0 || length > u32::MAX as u64 {
            return Err(invalid());
        }
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        Ok(Self {
            file,
            path,
            cid,
            root,
            length,
            received: 0,
            hash: blake3::Hasher::new(),
            failed: false,
        })
    }
    pub fn push_chunk(&mut self, bytes: &[u8], siblings: &[[u8; 32]]) -> io::Result<()> {
        if self.failed {
            return Err(invalid());
        }
        let result = self.push(bytes, siblings);
        if result.is_err() {
            self.failed = true;
            let _ = crate::remove_local_file(&self.path);
        }
        result
    }
    fn push(&mut self, bytes: &[u8], siblings: &[[u8; 32]]) -> io::Result<()> {
        if self.failed || self.received >= self.length {
            return Err(invalid());
        }
        let expected = (self.length - self.received).min(BAO_CHUNK_BYTES as u64) as usize;
        if bytes.len() != expected {
            return Err(invalid());
        }
        let chunks = self.length.div_ceil(BAO_CHUNK_BYTES as u64);
        let depth = chunks.next_power_of_two().trailing_zeros() as usize;
        if siblings.len() != depth {
            return Err(invalid());
        }
        let mut index = self.received / BAO_CHUNK_BYTES as u64;
        let mut root = leaf_hash(index, bytes);
        for sibling in siblings {
            root = if index & 1 == 0 {
                parent_hash(root, *sibling)
            } else {
                parent_hash(*sibling, root)
            };
            index >>= 1;
        }
        if root != self.root {
            return Err(invalid());
        }
        self.file.write_all(bytes)?;
        self.hash.update(bytes);
        self.received += bytes.len() as u64;
        Ok(())
    }
    /// Caller retains the CAS retention lock through publication and pinning.
    pub fn finish(&mut self) -> io::Result<&std::path::Path> {
        if self.failed
            || self.received != self.length
            || self.hash.finalize().as_bytes() != &self.cid
        {
            self.failed = true;
            let _ = crate::remove_local_file(&self.path);
            return Err(invalid());
        }
        self.file.sync_all()?;
        Ok(&self.path)
    }
}
impl Drop for BaoVerifiedStreamWriter {
    fn drop(&mut self) {
        let _ = crate::remove_local_file(&self.path);
    }
}

impl crate::LocalCasStore {
    /// Explicit serial startup migration, before online stream admission.
    /// Decoder history is bounded to 8MiB; reserve a separate 16MiB startup
    /// workspace. Call per descriptor, never collect all objects in memory.
    /// Decode/hash/length failure preserves the original bytes. Publication sync
    /// failure is reported while retaining the verified replacement.
    pub fn normalize_legacy_blob(
        &self,
        cid: &[u8; 32],
        byte_len: u32,
    ) -> Result<bool, oasis7_proto::world_error::WorldError> {
        if self.hash_algorithm() != crate::HashAlgorithm::Blake3 {
            return Err(invalid().into());
        }
        let _guard = self.acquire_retention_guard()?;
        self.normalize_legacy_blob_unlocked(cid, byte_len)
    }
    pub(super) fn normalize_legacy_blob_unlocked(
        &self,
        cid: &[u8; 32],
        byte_len: u32,
    ) -> Result<bool, oasis7_proto::world_error::WorldError> {
        let hash = blake3::Hash::from(*cid).to_hex().to_string();
        let destination = self.blob_path(&hash)?;
        let Some(input) = crate::store::open_existing_blob(&destination)? else {
            return Ok(false);
        };
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let sequence = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let temporary = self
            .blobs_dir
            .join(format!(".normalize-{}-{sequence}", std::process::id()));
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        let result = (|| {
            let (_, receipt) = crate::local_blob_codec::decode_local_blob_with(
                crate::HashAlgorithm::Blake3,
                &hash,
                input,
                byte_len as usize,
                Some(23),
                |reader| std::io::copy(reader, &mut output).map(|_| ()),
            )?;
            if receipt.decoded_bytes != byte_len as usize {
                return Err(invalid().into());
            }
            output.sync_all()?;
            drop(output);
            #[cfg(windows)]
            crate::windows_local::publish(&temporary, &destination)?;
            #[cfg(not(windows))]
            std::fs::rename(&temporary, &destination)?;
            #[cfg(unix)]
            File::open(&self.blobs_dir)?.sync_all()?;
            Ok(true)
        })();
        if result.is_err() {
            let _ = crate::remove_local_file(temporary);
        }
        result
    }
    /// Atomically verify and pin a presign hit, excluding GC between the two.
    /// The gateway owns expiry/removal of this private staging scope.
    pub fn pin_verified_blob_if_present(
        &self,
        cid: &[u8; 32],
        byte_len: u32,
        scope: &str,
    ) -> Result<bool, oasis7_proto::world_error::WorldError> {
        crate::pin_store::check_public_pin_scope(scope)?;
        let proof = self
            .verified_existing(cid, byte_len, false)
            .map_err(|error| match error {
                crate::local_blob_codec::OnlineDecodeError::Window(e)
                | crate::local_blob_codec::OnlineDecodeError::Other(e) => e,
            })?;
        proof
            .map(|proof| proof.pin(scope))
            .transpose()
            .map(|result| result.is_some())
    }

    pub(super) fn verified_existing(
        &self,
        cid: &[u8; 32],
        byte_len: u32,
        preparation: bool,
    ) -> Result<Option<ExistingBlob<'_>>, crate::local_blob_codec::OnlineDecodeError> {
        use crate::local_blob_codec::OnlineDecodeError::Other;
        if self.hash_algorithm() != crate::HashAlgorithm::Blake3 {
            return Err(Other(invalid().into()));
        }
        let guard = self.acquire_retention_guard().map_err(Other)?;
        if preparation
            && !self
                .normalize_legacy_blob_unlocked(cid, byte_len)
                .map_err(Other)?
        {
            return Ok(None);
        }
        let hash = hex::encode(cid);
        let path = self.blob_path(&hash).map_err(Other)?;
        let Some(file) = crate::store::open_existing_blob(&path).map_err(|e| Other(e.into()))?
        else {
            return Ok(None);
        };
        let receipt = crate::local_blob_codec::verify_online(&hash, file, byte_len)?;
        if receipt.decoded_bytes != byte_len as usize {
            return Err(Other(crate::WorldError::DistributedValidationFailed {
                reason: "blob exact length mismatch".into(),
            }));
        }
        // Complete a visible but not yet directory-synced concurrent publication.
        #[cfg(windows)]
        crate::windows_local::confirm_namespace(&self.blobs_dir, &path)
            .map_err(|e| Other(e.into()))?;
        #[cfg(unix)]
        File::open(&self.blobs_dir)
            .and_then(|dir| dir.sync_all())
            .map_err(|e| Other(e.into()))?;
        Ok(Some(ExistingBlob {
            store: self,
            _guard: guard,
            cid: *cid,
            byte_len,
        }))
    }

    /// Verify an existing blob without materializing its contents. Missing is false;
    /// corruption, incompatible hashing, length mismatch and I/O fail closed.
    pub fn has_verified_blob_with_len(
        &self,
        cid: &[u8; 32],
        byte_len: u32,
    ) -> Result<bool, oasis7_proto::world_error::WorldError> {
        if self.hash_algorithm() != crate::HashAlgorithm::Blake3 {
            return Err(invalid().into());
        }
        let hash = blake3::Hash::from(*cid).to_hex().to_string();
        let path = self.blob_path(&hash)?;
        let Some(file) = crate::store::open_existing_blob(&path)? else {
            return Ok(false);
        };
        let (_, receipt) = crate::local_blob_codec::decode_local_blob_with(
            crate::HashAlgorithm::Blake3,
            &hash,
            file,
            byte_len as usize,
            Some(crate::local_blob_codec::ONLINE_WINDOW_LOG),
            |reader| std::io::copy(reader, &mut std::io::sink()).map(|_| ()),
        )?;
        if receipt.decoded_bytes != byte_len as usize {
            return Err(invalid().into());
        }
        Ok(true)
    }
}

pub(super) fn durable_pin(
    store: &crate::LocalCasStore,
    hash: &str,
    scope: &str,
) -> Result<(), oasis7_proto::world_error::WorldError> {
    let path = store.pin_scope_shard_path(scope, hash)?;
    let parent = path.parent().ok_or_else(invalid)?;
    std::fs::create_dir_all(parent)?;
    crate::write_json_atomic(
        &crate::PinFile {
            pins: [hash.to_owned()].into_iter().collect(),
        },
        &path,
    )?;
    #[cfg(unix)]
    sync_ancestors(parent, store.root(), |dir| File::open(dir)?.sync_all())?;
    #[cfg(windows)]
    crate::windows_local::confirm_namespace(parent, &path)?;
    Ok(())
}
#[cfg(unix)]
fn sync_ancestors(
    start: &std::path::Path,
    root: &std::path::Path,
    mut sync: impl FnMut(&std::path::Path) -> io::Result<()>,
) -> io::Result<()> {
    for dir in start.ancestors() {
        sync(dir)?;
        if dir == root {
            return Ok(());
        }
    }
    Err(invalid())
}

#[cfg(all(test, unix))]
mod durability_tests {
    struct TempDir(std::path::PathBuf);
    impl TempDir {
        fn new(prefix: &str) -> Self {
            static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            let id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Self(std::env::temp_dir().join(format!("{prefix}-{}-{id}", std::process::id())))
        }
        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn retry_existing_blob_requires_successful_directory_sync() {
        let temp = TempDir::new("o7-publication-sync");
        let root = temp.path();
        let store = crate::LocalCasStore::new(root);
        std::fs::create_dir_all(root).unwrap();
        let data = b"durable retry";
        let cid = *blake3::hash(data).as_bytes();
        let mut writer = super::BaoVerifiedStreamWriter::new(
            root.join("upload"),
            cid,
            super::leaf_hash(0, data),
            data.len() as u64,
        )
        .unwrap();
        writer.push_chunk(data, &[]).unwrap();
        let fail = |_: &std::path::Path| Err(std::io::Error::other("injected blob directory sync"));
        assert!(
            writer
                .publish_with_sync(&store, "retry", None, fail)
                .is_err()
        );
        assert_eq!(
            std::fs::read(
                store
                    .blob_path(blake3::Hash::from(cid).to_hex().as_ref())
                    .unwrap()
            )
            .unwrap(),
            data
        );
        // The second attempt takes AlreadyExists and must still fail closed.
        assert!(
            writer
                .publish_with_sync(&store, "retry", None, fail)
                .is_err()
        );
        let mut synced = false;
        writer
            .publish_with_sync(&store, "retry", None, |directory| {
                assert_eq!(directory, store.blobs_dir);
                synced = true;
                std::fs::File::open(directory)?.sync_all()
            })
            .unwrap();
        assert!(synced);
        drop(writer);
    }

    #[test]
    fn paid_publication_checks_existing_bytes_and_stops_before_pin() {
        use super::*;
        use std::{fs, os::unix::fs::MetadataExt};
        let temp = TempDir::new("o7-paid-publication");
        let root = temp.path();
        let store = crate::LocalCasStore::new(root);
        fs::create_dir(root).unwrap();
        let bytes = vec![b'A'; 96 << 10];
        let cid = *blake3::hash(&bytes).as_bytes();
        let hash = hex::encode(cid);
        let dest = store.blob_path(&hash).unwrap();
        let pin = |scope| store.pin_scope_shard_path(scope, &hash).unwrap();
        let mut writer = BaoVerifiedStreamWriter::new(
            root.join("staged"),
            cid,
            leaf_hash(0, &bytes),
            bytes.len() as u64,
        )
        .unwrap();
        writer.push_chunk(&bytes, &[]).unwrap();
        let receipt_cost = |scope| paid_receipt_bytes(store.root(), scope).unwrap();
        let memory = MemoryBudget::new(PAID_PUBLISH_BYTES + receipt_cost("physical"), 0).unwrap();
        let mut accept = |_, _| Ok(());
        macro_rules! paid {
            ($physical:expr) => {
                PaidPublishBudget {
                    memory: &memory,
                    physical_bytes: &mut $physical,
                    charge_work: &mut accept,
                }
            };
        }
        let fresh_fee = receipt_cost("fresh");
        let fresh_pool = MemoryBudget::new(PAID_PUBLISH_BYTES + fresh_fee, 0).unwrap();
        let tail = paid_durable_work(&pin("fresh"), &writer.path, &dest).unwrap();
        let staged_bytes = bytes.len() as u64;
        let full = (
            tail.0 + 10 + staged_bytes.div_ceil(64),
            tail.1 + staged_bytes,
        );
        for (less_visits, less_bytes) in [(1, 0), (0, 1), (0, 0)] {
            let (mut visits, mut work_bytes) = (full.0 - less_visits, full.1 - less_bytes);
            let mut observed_tail = false;
            let outcome = writer.publish_paid(
                &store,
                "fresh",
                PaidPublishBudget {
                    memory: &fresh_pool,
                    physical_bytes: &mut 0,
                    charge_work: &mut |v, b| {
                        observed_tail |= (v, b) == tail;
                        if v > visits || b > work_bytes {
                            return Err(io::Error::other("durable work exhausted"));
                        }
                        visits -= v;
                        work_bytes -= b;
                        Ok(())
                    },
                },
            );
            assert!(observed_tail);
            if (less_visits, less_bytes) == (0, 0) {
                let fresh = outcome.unwrap();
                assert_eq!((visits, work_bytes), (0, 0));
                assert!(fresh.belongs_to(&store, "fresh"));
                assert_eq!(
                    fs::metadata(pin("fresh")).unwrap().len(),
                    PAID_PIN_JSON_BYTES
                );
                assert_eq!((fresh.cid(), fresh.byte_len()), (cid, bytes.len() as u32));
                assert_eq!(fresh.reserved_bytes(), fresh_fee);
                assert!(fresh.uses_budget(&fresh_pool));
                assert_eq!(fresh_pool.used(), fresh_fee);
                drop(fresh);
            } else {
                assert!(format!("{:?}", outcome.unwrap_err()).contains("durable work exhausted"));
                assert!(!pin("fresh").exists() && !dest.exists());
            }
            assert_eq!(fresh_pool.used(), 0);
        }
        let mut exact = bytes.len() as u64 + 1;
        writer.publish_paid(&store, "raw", paid!(exact)).unwrap();
        assert_eq!(exact, 0);
        fs::remove_file(&dest).unwrap();
        let mut wrapped = b"O7CBLOB1".to_vec();
        wrapped.extend((bytes.len() as u64).to_le_bytes());
        wrapped.extend(hash.as_bytes());
        let mut encoder = zstd::stream::Encoder::new(Vec::new(), 3).unwrap();
        encoder
            .window_log(crate::local_blob_codec::ONLINE_WINDOW_LOG)
            .unwrap();
        encoder.write_all(&bytes).unwrap();
        wrapped.extend(encoder.finish().unwrap());
        fs::write(&dest, &wrapped).unwrap();
        let wire_len = wrapped.len() as u64;
        let mut budget = wire_len + 1;
        writer
            .publish_paid(&store, "wrapped", paid!(budget))
            .unwrap();
        assert_eq!(budget, 0);
        let original_pin = fs::read(pin("wrapped")).unwrap();

        let short = MemoryBudget::new(PAID_PUBLISH_BYTES + receipt_cost("memory") - 1, 0).unwrap();
        let native_work = 1 << crate::local_blob_codec::ONLINE_WINDOW_LOG;
        for (scope, memory, mut io_bytes, reject) in [
            ("memory", &short, wire_len + 1, 0),
            ("physical", &memory, wire_len, 0),
            ("native", &memory, wire_len + 1, 1),
            ("late", &memory, wire_len + 1, 2),
            ("wrapped", &memory, wire_len + 1 + PAID_PIN_PROBE_BYTES, 2),
        ] {
            let tail = paid_durable_work(&pin(scope), &writer.path, &dest).unwrap();
            let err = writer
                .publish_paid(
                    &store,
                    scope,
                    PaidPublishBudget {
                        memory,
                        physical_bytes: &mut io_bytes,
                        charge_work: &mut |visits, bytes| {
                            if (reject == 1 && (native_work..(96 << 10)).contains(&bytes))
                                || (reject == 2 && (visits, bytes) == tail)
                            {
                                return Err(io::Error::new(
                                    io::ErrorKind::Interrupted,
                                    "cancelled before pin",
                                ));
                            }
                            Ok(())
                        },
                    },
                )
                .unwrap_err();
            if reject != 0 {
                assert!(format!("{err:?}").contains("cancelled before pin"));
            }
            assert!(scope == "wrapped" || !pin(scope).exists());
            assert_eq!(fs::read(&dest).unwrap(), wrapped);
            assert_eq!(fs::read(pin("wrapped")).unwrap(), original_pin);
            assert_eq!(memory.used(), 0);
        }
        let fail = |_: &std::path::Path| Err(io::Error::other("blob namespace not durable"));
        let sync_err = writer
            .publish_with_sync(&store, "sync", Some(paid!(wire_len + 1)), fail)
            .unwrap_err();
        assert!(format!("{sync_err:?}").contains("blob namespace not durable"));
        assert!(!pin("sync").exists());
        assert_eq!(fs::read(&dest).unwrap(), wrapped);
        // A fresh link remains visible when its namespace sync is refused.
        // The paid retry must qualify that same inode and sync it, not replace it.
        let original = b"fresh paid publication reconciliation";
        let cid = *blake3::hash(original).as_bytes();
        let hash = hex::encode(cid);
        let linked = store.blob_path(&hash).unwrap();
        let retry_pin = store.pin_scope_shard_path("retry", &hash).unwrap();
        let mut retry = BaoVerifiedStreamWriter::new(
            root.join("retry-staged"),
            cid,
            leaf_hash(0, original),
            original.len() as u64,
        )
        .unwrap();
        retry.push_chunk(original, &[]).unwrap();
        assert!(!linked.exists() && !retry_pin.exists());
        let fresh_error = retry
            .publish_with_sync(&store, "retry", Some(paid!(0)), fail)
            .unwrap_err();
        assert!(format!("{fresh_error:?}").contains("blob namespace not durable"));
        assert!(!retry_pin.exists());
        assert_eq!(fs::read(&linked).unwrap(), original);
        let previous = fs::metadata(&linked).unwrap();
        let mut remaining = original.len() as u64 + 1;
        let recovered = retry
            .publish_paid(&store, "retry", paid!(remaining))
            .unwrap();
        assert!(recovered.belongs_to(&store, "retry"));
        assert_eq!(
            (recovered.cid(), recovered.byte_len()),
            (cid, original.len() as u32)
        );
        assert_eq!(remaining, 0);
        assert_eq!(fs::read(&linked).unwrap(), original);
        let current = fs::metadata(&linked).unwrap();
        assert_eq!(
            (current.dev(), current.ino()),
            (previous.dev(), previous.ino())
        );
        store
            .verify_pin_scope_shard("retry", &hash, &[hash.clone()].into_iter().collect())
            .unwrap();
        assert_eq!(store.list_pin_scope_shards("retry").unwrap(), [hash]);
        drop(recovered);
        assert_eq!(memory.used(), 0);
        drop(retry);

        for wrong in [vec![b'B'; bytes.len()], vec![b'A'; bytes.len() + 1]] {
            fs::write(&dest, &wrong).unwrap();
            let mut remaining = u64::MAX;
            assert!(
                writer
                    .publish_paid(&store, "invalid", paid!(remaining))
                    .is_err()
            );
            assert!(!pin("invalid").exists());
            assert_eq!(fs::read(&dest).unwrap(), wrong);
        }
        drop(writer);
    }

    #[test]
    fn pin_ancestors_sync_leaf_to_root_and_stop_on_failure() {
        use std::path::Path;
        let mut seen = Vec::new();
        super::sync_ancestors(Path::new("/store/pins/scope"), Path::new("/store"), |dir| {
            seen.push(dir.to_path_buf());
            Ok(())
        })
        .unwrap();
        assert_eq!(
            seen,
            ["/store/pins/scope", "/store/pins", "/store"].map(std::path::PathBuf::from)
        );
        seen.clear();
        assert!(
            super::sync_ancestors(Path::new("/store/pins/scope"), Path::new("/store"), |dir| {
                seen.push(dir.to_path_buf());
                if seen.len() == 2 {
                    Err(std::io::Error::other("injected fsync failure"))
                } else {
                    Ok(())
                }
            })
            .is_err()
        );
        assert_eq!(seen.len(), 2);
    }
}
