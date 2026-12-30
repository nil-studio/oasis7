//! Bounded publication of one private checkpoint export to local CAS.

use crate::{HashAlgorithm, LocalCasStore, PinFile, to_canonical_cbor, write_json_atomic};
use oasis7_proto::{
    distributed::{SnapshotManifest, StateChunkRef},
    memory_budget::{MemoryBudget, MemoryClass},
    world_error::WorldError,
};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{self, Read, Seek},
};

pub(crate) const CHECKPOINT_CHUNK_BYTES: usize = 256 * 1024;
// RootSetV1 accepts world identifiers up to 256 encoded bytes.
const MAX_CHECKPOINT_WORLD_ID_BYTES: usize = 256;
const MAX_CHECKPOINT_PIN_COMPONENT_BYTES: usize = 255;

pub struct CheckpointExport<'a> {
    pub world_id: &'a str,
    pub epoch: u64,
    pub byte_len: u64,
    pub blake3: blake3::Hash,
    pub max_chunks: usize,
}

impl LocalCasStore {
    /// Store the exact contents of a completed private export, then publish an
    /// immutable scoped pin receipt. Repeating the same export and shard is
    /// idempotent. A successful return supplies the manifest CID to the
    /// archive-head publisher; it does not change the active archive.
    ///
    /// The budget pays for the reused input buffer. The caller's chunk limit
    /// bounds the manifest and pin metadata. Blob encoding uses the existing
    /// CAS codec and its separate workspace.
    // dark: #8601
    pub fn stage_checkpoint_file(
        &self,
        scope: &str,
        shard: &str,
        source: &mut File,
        export: CheckpointExport<'_>,
        budget: &MemoryBudget,
    ) -> Result<String, WorldError> {
        if !cfg!(any(unix, windows))
            || self.hash_algorithm() != HashAlgorithm::Blake3
            || export.byte_len == 0
        {
            return Err(invalid("unsupported CAS store or checkpoint export"));
        }
        validate_checkpoint_descriptor(export.world_id, scope, shard)?;
        let path = self.pin_scope_shard_path(scope, shard)?;
        let count = export.byte_len.div_ceil(CHECKPOINT_CHUNK_BYTES as u64);
        let count = usize::try_from(count)
            .ok()
            .filter(|&count| count <= export.max_chunks)
            .ok_or_else(|| invalid("checkpoint exceeds its chunk limit"))?;
        let metadata = source.metadata()?;
        if !metadata.is_file() || metadata.len() != export.byte_len {
            return Err(invalid("checkpoint export length differs from descriptor"));
        }

        let buffer_len = export.byte_len.min(CHECKPOINT_CHUNK_BYTES as u64) as usize;
        let _input_memory = budget
            .reserve(buffer_len, MemoryClass::Ordinary)
            .map_err(|_| invalid("checkpoint chunk input buffer exceeds memory budget"))?;
        let mut buffer = Vec::new();
        buffer
            .try_reserve_exact(buffer_len)
            .map_err(|_| invalid("checkpoint chunk input allocation failed"))?;
        buffer.resize(buffer_len, 0);
        let mut chunks = Vec::new();
        chunks
            .try_reserve_exact(count)
            .map_err(|_| invalid("checkpoint manifest chunk allocation failed"))?;

        crate::create_directory_durable(self.root())?;
        let _retention = self.lock_retention()?;
        source.rewind()?;
        let mut hash = blake3::Hasher::new();
        let mut remaining = export.byte_len;
        let mut pins = BTreeSet::new();
        for index in 0..count {
            let len = remaining.min(buffer_len as u64) as usize;
            let chunk = &mut buffer[..len];
            source.read_exact(chunk)?;
            hash.update(chunk);
            let content_hash = self.put_bytes_without_retention_lock(chunk)?;
            pins.insert(content_hash.clone());
            chunks.push(StateChunkRef {
                chunk_id: format!("{}-{index:04}", export.epoch),
                content_hash,
                size_bytes: len as u64,
            });
            remaining -= len as u64;
        }
        if source.read(&mut [0])? != 0 || hash.finalize() != export.blake3 {
            return Err(invalid("checkpoint export content differs from descriptor"));
        }
        let manifest = SnapshotManifest {
            world_id: export.world_id.to_owned(),
            epoch: export.epoch,
            chunks,
            state_root: export.blake3.to_hex().to_string(),
        };
        let manifest_cid = self.put_bytes_without_retention_lock(&to_canonical_cbor(&manifest)?)?;
        pins.insert(manifest_cid.clone());

        // Persist the blob namespace before publishing its references.
        crate::sync_local_directory(self.blobs_dir())?;
        let parent = path
            .parent()
            .ok_or_else(|| invalid("checkpoint pin shard is missing its parent"))?;
        let scopes_dir = self.root().join(crate::PIN_SCOPES_DIR);
        crate::create_directory_durable(&scopes_dir)?;
        crate::create_directory_durable(parent)?;
        crate::sync_local_directory(&scopes_dir)?;
        crate::sync_local_directory(self.root())?;
        match fs::symlink_metadata(&path) {
            Ok(_) => self.verify_pin_scope_shard_unlocked(scope, shard, &pins)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                write_json_atomic(&PinFile { pins }, &path)?;
            }
            Err(error) => return Err(error.into()),
        }
        crate::sync_local_directory(parent)?;
        Ok(manifest_cid)
    }
}

pub(super) fn validate_checkpoint_descriptor(
    world_id: &str,
    scope: &str,
    shard: &str,
) -> Result<(), WorldError> {
    if !(1..=MAX_CHECKPOINT_WORLD_ID_BYTES).contains(&world_id.len())
        || scope.len() > MAX_CHECKPOINT_PIN_COMPONENT_BYTES
        || shard.len() > MAX_CHECKPOINT_PIN_COMPONENT_BYTES - ".json".len()
    {
        return Err(invalid("checkpoint descriptor text exceeds its bounds"));
    }
    crate::pin_store::check_public_pin_scope(scope)
}

pub(super) fn invalid(reason: &str) -> WorldError {
    WorldError::DistributedValidationFailed {
        reason: reason.into(),
    }
}

#[cfg(all(test, any(unix, windows)))]
#[path = "checkpoint_chunks_tests.rs"]
mod tests;
