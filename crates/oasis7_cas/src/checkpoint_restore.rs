//! Isolated file recovery from a trusted checkpoint manifest and its exact pin shard.

use crate::{
    HashAlgorithm, LocalCasStore, checkpoint_chunks::invalid, decode_local_blob_with,
    store::open_existing_blob, to_canonical_cbor,
};
use oasis7_proto::{
    distributed::SnapshotManifest,
    memory_budget::{MemoryBudget, MemoryClass},
    world_error::WorldError,
};
use std::{
    collections::BTreeSet,
    fs::File,
    io::{self, Read, Seek, Write},
};

// O7 checkpoint manifests use the existing CBOR struct. Fixed field names,
// one <=256-byte world ID and one BLAKE3 hex root fit in the header bound.
// A row contains a <=41-byte epoch/index name, a 64-byte CID and a u64 size.
const MANIFEST_HEADER_BOUND: usize = 512;
const MANIFEST_ROW_BOUND: usize = 160;
const CHECKPOINT_READ_SCRATCH_BYTES: usize = 128 * 1024;
// Pinned Serde reserves at most 1 MiB on its initial sequence hint. The
// per-wire-byte allowance additionally covers typed rows, canonical Value
// maps, their keys, and the canonical comparison output.
const MANIFEST_SERDE_INITIAL_BYTES: usize = 1024 * 1024;
const MANIFEST_CANONICAL_SCRATCH_FACTOR: usize = 64;

pub struct PinnedCheckpoint<'a> {
    pub world_id: &'a str,
    pub epoch: u64,
    pub manifest_cid: blake3::Hash,
    pub max_bytes: u64,
    pub max_chunks: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub struct RestoredCheckpoint {
    pub byte_len: u64,
    pub blake3: blake3::Hash,
}

impl LocalCasStore {
    /// Reconstruct a trusted manifest into a newly created private output file.
    /// The caller selects the manifest CID from its authenticated archive. The
    /// output is provisional until success and is rewound for the replay reader.
    /// This operation neither changes retention state nor selects a replay head.
    // dark: #8601
    pub fn restore_checkpoint_file(
        &self,
        scope: &str,
        shard: &str,
        checkpoint: PinnedCheckpoint<'_>,
        destination: &mut File,
        memory: &MemoryBudget,
    ) -> Result<RestoredCheckpoint, WorldError> {
        if !cfg!(any(unix, windows)) || self.hash_algorithm() != HashAlgorithm::Blake3 {
            return Err(invalid("unsupported CAS store for checkpoint restore"));
        }
        crate::checkpoint_chunks::validate_checkpoint_descriptor(
            checkpoint.world_id,
            scope,
            shard,
        )?;
        self.pin_scope_shard_path(scope, shard)?;
        let output = destination.metadata()?;
        if !output.is_file() || output.len() != 0 {
            return Err(invalid(
                "checkpoint destination must be an empty regular file",
            ));
        }
        if checkpoint.max_bytes == 0 || checkpoint.max_chunks == 0 {
            return Err(invalid(
                "checkpoint restore exceeds its byte or chunk bound",
            ));
        }
        let maximum_chunks = checkpoint.max_chunks.min(
            usize::try_from(
                checkpoint
                    .max_bytes
                    .div_ceil(crate::CHECKPOINT_CHUNK_BYTES as u64),
            )
            .unwrap_or(usize::MAX),
        );
        let maximum = maximum_chunks
            .checked_mul(MANIFEST_ROW_BOUND)
            .and_then(|n| n.checked_add(MANIFEST_HEADER_BOUND))
            .ok_or_else(|| invalid("checkpoint manifest bound overflow"))?;
        let _scratch = memory
            .reserve(CHECKPOINT_READ_SCRATCH_BYTES, MemoryClass::Ordinary)
            .map_err(|_| invalid("checkpoint restore read scratch exceeds memory budget"))?;
        let _retention = self.lock_retention()?;
        let manifest_cid = checkpoint.manifest_cid.to_hex().to_string();
        let _metadata_memory = memory
            .reserve(maximum, MemoryClass::Ordinary)
            .map_err(|_| invalid("checkpoint restore manifest input exceeds memory budget"))?;
        let mut bytes = buffer(maximum)?;
        let length = self.read_checkpoint_blob(&manifest_cid, &mut bytes, memory)?;
        let bytes = &bytes[..length];
        let graph_workspace = maximum
            .checked_mul(MANIFEST_CANONICAL_SCRATCH_FACTOR)
            .and_then(|bytes| bytes.checked_add(MANIFEST_SERDE_INITIAL_BYTES))
            .ok_or_else(|| invalid("checkpoint restore manifest workspace overflow"))?;
        let _graph = memory
            .reserve(graph_workspace, MemoryClass::Ordinary)
            .map_err(|_| invalid("checkpoint restore manifest workspace exceeds memory budget"))?;
        let manifest: SnapshotManifest = serde_cbor::from_slice(bytes)?;
        if manifest.world_id != checkpoint.world_id
            || manifest.epoch != checkpoint.epoch
            || manifest.chunks.is_empty()
            || manifest.chunks.len() > maximum_chunks
            || !canonical_cid(&manifest.state_root)
            || to_canonical_cbor(&manifest)? != bytes
        {
            return Err(invalid(
                "checkpoint manifest differs from its expected format or identity",
            ));
        }

        let mut byte_len = 0u64;
        let mut pins = BTreeSet::from([manifest_cid]);
        for (index, chunk) in manifest.chunks.iter().enumerate() {
            const CHUNK_BYTES: u64 = crate::CHECKPOINT_CHUNK_BYTES as u64;
            let final_chunk = index + 1 == manifest.chunks.len();
            if chunk.chunk_id != format!("{}-{index:04}", manifest.epoch)
                || !(1..=CHUNK_BYTES).contains(&chunk.size_bytes)
                || (!final_chunk && chunk.size_bytes != CHUNK_BYTES)
                || !canonical_cid(&chunk.content_hash)
            {
                return Err(invalid("invalid checkpoint chunk layout"));
            }
            byte_len = byte_len
                .checked_add(chunk.size_bytes)
                .filter(|&bytes| bytes <= checkpoint.max_bytes)
                .ok_or_else(|| invalid("checkpoint restore exceeds its byte bound"))?;
            pins.insert(chunk.content_hash.clone());
        }
        self.verify_pin_scope_shard_unlocked(scope, shard, &pins)?;
        let chunk_buffer_len = byte_len.min(crate::CHECKPOINT_CHUNK_BYTES as u64) as usize;
        let _chunk_memory = memory
            .reserve(chunk_buffer_len, MemoryClass::Ordinary)
            .map_err(|_| invalid("checkpoint restore chunk input exceeds memory budget"))?;
        let mut chunk_buffer = buffer(chunk_buffer_len)?;

        destination.rewind()?;
        let restored =
            self.write_checkpoint_chunks(&manifest, &mut chunk_buffer, destination, memory);
        match restored {
            Ok(blake3) => {
                destination.rewind()?;
                Ok(RestoredCheckpoint { byte_len, blake3 })
            }
            Err(error) => {
                destination.set_len(0)?;
                destination.rewind()?;
                Err(error)
            }
        }
    }

    fn write_checkpoint_chunks(
        &self,
        manifest: &SnapshotManifest,
        buffer: &mut [u8],
        destination: &mut File,
        memory: &MemoryBudget,
    ) -> Result<blake3::Hash, WorldError> {
        let mut hash = blake3::Hasher::new();
        for chunk in &manifest.chunks {
            let content = &mut buffer[..chunk.size_bytes as usize];
            if self.read_checkpoint_blob(&chunk.content_hash, content, memory)? != content.len() {
                return Err(invalid("checkpoint chunk length differs from its manifest"));
            }
            hash.update(content);
            destination.write_all(content)?;
        }
        let digest = hash.finalize();
        if digest.to_hex().as_str() != manifest.state_root {
            return Err(invalid("checkpoint root differs from its manifest"));
        }
        Ok(digest)
    }

    fn read_checkpoint_blob(
        &self,
        cid: &str,
        buffer: &mut [u8],
        memory: &MemoryBudget,
    ) -> Result<usize, WorldError> {
        let mut file =
            open_existing_blob(&self.blob_path(cid)?)?.ok_or_else(|| WorldError::BlobNotFound {
                content_hash: cid.to_owned(),
            })?;
        let mut prefix = Vec::with_capacity(crate::COMPRESSED_BLOB_MAGIC.len());
        (&mut file)
            .take(crate::COMPRESSED_BLOB_MAGIC.len() as u64)
            .read_to_end(&mut prefix)?;
        let _decoder = if prefix == crate::COMPRESSED_BLOB_MAGIC {
            let bytes = crate::verified_retention::PREPARATION_BYTES;
            Some(
                memory
                    .reserve(bytes, MemoryClass::Ordinary)
                    .map_err(|_| invalid("checkpoint compressed decoder exceeds memory budget"))?,
            )
        } else {
            None
        };
        let source = io::Cursor::new(prefix).chain(file);
        let (length, _) = decode_local_blob_with(
            self.hash_algorithm(),
            cid,
            source,
            buffer.len(),
            // All current and legacy O7 checkpoint blobs use the local level-3 writer.
            Some(23),
            |reader| {
                let mut length = 0;
                while length < buffer.len() {
                    let count = reader.read(&mut buffer[length..])?;
                    if count == 0 {
                        break;
                    }
                    length += count;
                }
                Ok(length)
            },
        )?;
        Ok(length)
    }
}

fn canonical_cid(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn buffer(length: usize) -> Result<Vec<u8>, WorldError> {
    let mut buffer = Vec::new();
    buffer
        .try_reserve_exact(length)
        .map_err(|_| invalid("checkpoint restore buffer allocation failed"))?;
    buffer.resize(length, 0);
    Ok(buffer)
}

#[cfg(all(test, any(unix, windows)))]
#[path = "checkpoint_restore_tests.rs"]
mod tests;
