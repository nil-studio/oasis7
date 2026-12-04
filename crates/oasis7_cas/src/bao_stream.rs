//! O7 chunk-proof v1 (not standard Bao wire), with independent BLAKE3 CID.
use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    path::PathBuf,
};
pub const BAO_CHUNK_BYTES: usize = 262_144;
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid CAS stream")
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
        #[cfg(windows)]
        let cid = self.cid;
        self.publish_with_sync(store, pin_scope, |directory| {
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
        mut sync_directory: impl FnMut(&std::path::Path) -> io::Result<()>,
    ) -> Result<PublishedBlob, oasis7_proto::world_error::WorldError> {
        if store.hash_algorithm() != crate::HashAlgorithm::Blake3 {
            return Err(invalid().into());
        }
        self.finish()?;
        let _guard = store.acquire_retention_guard()?;
        let cid = blake3::Hash::from(self.cid).to_hex().to_string();
        let destination = store.blob_path(&cid)?;
        let pin_path = store.pin_scope_shard_path(pin_scope, &cid)?;
        let had_pin = match std::fs::symlink_metadata(&pin_path) {
            Ok(_) => true,
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => return Err(error.into()),
        };
        let published: Result<(), oasis7_proto::world_error::WorldError> = (|| {
            durable_pin(store, &cid, pin_scope)?;
            // hard_link is create-if-absent: a concurrent publisher is never overwritten.
            match std::fs::hard_link(&self.path, &destination) {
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
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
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
    #[test]
    fn retry_existing_blob_requires_successful_directory_sync() {
        let root = std::env::temp_dir().join(format!("o7-publication-sync-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let store = crate::LocalCasStore::new(&root);
        std::fs::create_dir_all(&root).unwrap();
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
        assert!(writer.publish_with_sync(&store, "retry", fail).is_err());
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
        assert!(writer.publish_with_sync(&store, "retry", fail).is_err());
        let mut synced = false;
        writer
            .publish_with_sync(&store, "retry", |directory| {
                assert_eq!(directory, store.blobs_dir);
                synced = true;
                std::fs::File::open(directory)?.sync_all()
            })
            .unwrap();
        assert!(synced);
        drop(writer);
        std::fs::remove_dir_all(root).unwrap();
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
