//! Isolated file recovery from a trusted checkpoint manifest and its exact pin shard.

use crate::{
    HashAlgorithm, LocalCasStore, checkpoint_chunks::invalid,
    local_blob_codec::read_paid_blake3_file, store::open_existing_blob, to_canonical_cbor,
};
use oasis7_proto::{
    distributed::SnapshotManifest,
    memory_budget::{MemoryBudget, MemoryClass},
    world_error::WorldError,
};
use std::{
    collections::BTreeSet,
    fs::File,
    io::{self, Seek, Write},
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

/// The physical blob read allowance and continuing Work for checkpoint and archive reads.
/// The callback must only account for work and must not reacquire the store.
pub struct CheckpointReadBudget<'a> {
    pub physical_bytes: &'a mut u64,
    pub charge_work: &'a mut dyn FnMut(u64, u64) -> io::Result<()>,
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
        let mut physical_bytes = u64::MAX;
        self.restore_paid_checkpoint_file(
            scope,
            shard,
            checkpoint,
            destination,
            memory,
            CheckpointReadBudget {
                physical_bytes: &mut physical_bytes,
                charge_work: &mut |_, _| Ok(()),
            },
        )
    }

    /// Debit the physical manifest and chunk reads from one continuing budget.
    /// The output file remains private until its entire content is verified.
    // dark: #8601
    pub fn restore_paid_checkpoint_file(
        &self,
        scope: &str,
        shard: &str,
        checkpoint: PinnedCheckpoint<'_>,
        destination: &mut File,
        memory: &MemoryBudget,
        mut budget: CheckpointReadBudget<'_>,
    ) -> Result<RestoredCheckpoint, WorldError> {
        (budget.charge_work)(1, 0)?;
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
        let manifest_read_work = (maximum as u64)
            .checked_mul(3)
            .ok_or_else(|| invalid("checkpoint manifest Work overflow"))?;
        (budget.charge_work)(2, manifest_read_work)?;
        let _scratch = memory
            .reserve(CHECKPOINT_READ_SCRATCH_BYTES, MemoryClass::Ordinary)
            .map_err(|_| invalid("checkpoint restore read scratch exceeds memory budget"))?;
        let _retention = self.lock_retention()?;
        let manifest_cid = checkpoint.manifest_cid.to_hex().to_string();
        let _metadata_memory = memory
            .reserve(maximum, MemoryClass::Ordinary)
            .map_err(|_| invalid("checkpoint restore manifest input exceeds memory budget"))?;
        let mut bytes = buffer(maximum)?;
        let length =
            self.read_checkpoint_blob(&manifest_cid, &mut bytes, memory, budget.physical_bytes)?;
        let bytes = &bytes[..length];
        let graph_workspace = maximum
            .checked_mul(MANIFEST_CANONICAL_SCRATCH_FACTOR)
            .and_then(|bytes| bytes.checked_add(MANIFEST_SERDE_INITIAL_BYTES))
            .ok_or_else(|| invalid("checkpoint restore manifest workspace overflow"))?;
        let _graph = memory
            .reserve(graph_workspace, MemoryClass::Ordinary)
            .map_err(|_| invalid("checkpoint restore manifest workspace exceeds memory budget"))?;
        (budget.charge_work)(length as u64, 3 * length as u64)?;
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
        let height = usize::BITS - manifest.chunks.len().leading_zeros();
        for (index, chunk) in manifest.chunks.iter().enumerate() {
            let comparisons = u64::from(height + 1) * 24;
            (budget.charge_work)(comparisons, comparisons * 64)?;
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
        let pin_work = (pins.len() as u64)
            .checked_mul(u64::from(height + 1) * 24)
            .filter(|visits| *visits <= (u64::MAX - 256) / 128)
            .ok_or_else(|| invalid("checkpoint pin Work overflow"))?;
        (budget.charge_work)(pin_work, 128 * pin_work + 256)?;
        self.verify_pin_scope_shard_unlocked(scope, shard, &pins)?;
        let chunk_buffer_len = byte_len.min(crate::CHECKPOINT_CHUNK_BYTES as u64) as usize;
        let _chunk_memory = memory
            .reserve(chunk_buffer_len, MemoryClass::Ordinary)
            .map_err(|_| invalid("checkpoint restore chunk input exceeds memory budget"))?;
        let mut chunk_buffer = buffer(chunk_buffer_len)?;

        destination.rewind()?;
        let restored = self
            .write_checkpoint_chunks(
                &manifest,
                &mut chunk_buffer,
                destination,
                memory,
                &mut budget,
            )
            .and_then(|blake3| {
                destination.rewind()?;
                Ok(RestoredCheckpoint { byte_len, blake3 })
            });
        if restored.is_err() {
            destination.set_len(0)?;
            destination.rewind()?;
        }
        restored
    }

    fn write_checkpoint_chunks(
        &self,
        manifest: &SnapshotManifest,
        buffer: &mut [u8],
        destination: &mut File,
        memory: &MemoryBudget,
        budget: &mut CheckpointReadBudget<'_>,
    ) -> Result<blake3::Hash, WorldError> {
        let mut hash = blake3::Hasher::new();
        for chunk in &manifest.chunks {
            // Decode, verify the blob, hash the original image and write it.
            // Poll the same Work owner before each bounded native chunk.
            (budget.charge_work)(4, 4 * chunk.size_bytes)?;
            let content = &mut buffer[..chunk.size_bytes as usize];
            if self.read_checkpoint_blob(
                &chunk.content_hash,
                content,
                memory,
                budget.physical_bytes,
            )? != content.len()
            {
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
        physical_bytes: &mut u64,
    ) -> Result<usize, WorldError> {
        let file =
            open_existing_blob(&self.blob_path(cid)?)?.ok_or_else(|| WorldError::BlobNotFound {
                content_hash: cid.to_owned(),
            })?;
        let (length, _) = read_paid_blake3_file(
            file,
            cid,
            buffer.len(),
            memory,
            physical_bytes,
            "checkpoint compressed decoder exceeds memory budget",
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
