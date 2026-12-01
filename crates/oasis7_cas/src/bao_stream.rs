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
    ) -> Result<(), oasis7_proto::world_error::WorldError> {
        if store.hash_algorithm() != crate::HashAlgorithm::Blake3 {
            return Err(invalid().into());
        }
        self.finish()?;
        let _guard = store.acquire_retention_guard()?;
        let cid = blake3::Hash::from(self.cid).to_hex().to_string();
        let destination = store.blob_path(&cid)?;
        let pin_path = store.pin_scope_shard_path(pin_scope, &cid)?;
        let pin_parent = pin_path.parent().ok_or_else(invalid)?;
        std::fs::create_dir_all(pin_parent)?;
        let pins = crate::PinFile {
            pins: [cid.clone()].into_iter().collect(),
        };
        // Pin before namespace publication: a crash can retain an absent blob,
        // but can never expose an unpinned admitted reference to cooperative GC.
        crate::write_json_atomic(&pins, &pin_path)?;
        #[cfg(unix)]
        File::open(pin_parent)?.sync_all()?;
        // hard_link is create-if-absent: a concurrent publisher is never overwritten.
        match std::fs::hard_link(&self.path, &destination) {
            Ok(()) => {
                #[cfg(unix)]
                File::open(&store.blobs_dir)?.sync_all()?;
                Ok(())
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                crate::local_blob_codec::decode_local_blob_with(
                    crate::HashAlgorithm::Blake3,
                    &cid,
                    crate::store::open_existing_blob(&destination)?.ok_or_else(invalid)?,
                    self.length as usize,
                    Some(18),
                    |reader| std::io::copy(reader, &mut std::io::sink()).map(|_| ()),
                )
                .map(|_| ())
            }
            Err(error) => Err(error.into()),
        }
    }
    pub fn new(path: PathBuf, cid: [u8; 32], root: [u8; 32], length: u64) -> io::Result<Self> {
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
            let _ = std::fs::remove_file(&self.path);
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
            let _ = std::fs::remove_file(&self.path);
            return Err(invalid());
        }
        self.file.sync_all()?;
        Ok(&self.path)
    }
}
impl Drop for BaoVerifiedStreamWriter {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

impl crate::LocalCasStore {
    /// Atomically verify and pin a presign hit, excluding GC between the two.
    /// The gateway owns expiry/removal of this private staging scope.
    pub fn pin_verified_blob_if_present(
        &self,
        cid: &[u8; 32],
        byte_len: u32,
        scope: &str,
    ) -> Result<bool, oasis7_proto::world_error::WorldError> {
        let _guard = self.acquire_retention_guard()?;
        if !self.has_verified_blob_with_len(cid, byte_len)? {
            return Ok(false);
        }
        let hash = blake3::Hash::from(*cid).to_hex().to_string();
        let path = self.pin_scope_shard_path(scope, &hash)?;
        let parent = path.parent().ok_or_else(invalid)?;
        std::fs::create_dir_all(parent)?;
        crate::write_json_atomic(
            &crate::PinFile {
                pins: [hash].into_iter().collect(),
            },
            &path,
        )?;
        #[cfg(unix)]
        File::open(parent)?.sync_all()?;
        Ok(true)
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
            Some(18),
            |reader| std::io::copy(reader, &mut std::io::sink()).map(|_| ()),
        )?;
        if receipt.decoded_bytes != byte_len as usize {
            return Err(invalid().into());
        }
        Ok(true)
    }
}
