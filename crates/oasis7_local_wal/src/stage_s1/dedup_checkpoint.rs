//! The warm session watermarks for one Stage S1 checkpoint.
use super::{BUCKETS, DedupSlot64, DedupTable, MAX_SESSIONS};
use crate::stage_s1::anchored_metadata::WalScope;
use oasis7_proto::memory_budget::MemoryBudget;
use std::{
    fs::File,
    io::{self, Read, Seek, Write},
};

const MAGIC: &[u8; 4] = b"O7D1";
const HEADER_BYTES: usize = 80;
const SLOT_BYTES: usize = 64;
const BUFFER_BYTES: usize = 4096;
const SLOTS_PER_BUFFER: usize = BUFFER_BYTES / SLOT_BYTES;

/// The WAL watermark the checkpoint manifest associates with these slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DedupCheckpointBinding {
    pub scope: WalScope,
    pub tick: u64,
    pub ledger: [u8; 32],
}

impl DedupCheckpointBinding {
    fn header(self, count: u32) -> [u8; HEADER_BYTES] {
        let mut bytes = [0; HEADER_BYTES];
        bytes[..4].copy_from_slice(MAGIC);
        bytes[4..36].copy_from_slice(&self.scope.digest);
        bytes[36..44].copy_from_slice(&self.tick.to_le_bytes());
        bytes[44..76].copy_from_slice(&self.ledger);
        bytes[76..].copy_from_slice(&count.to_le_bytes());
        bytes
    }
}

impl DedupTable {
    /// Stream this paid table into an empty isolated file. Return the BLAKE3
    /// digest of the exact bytes for the enclosing checkpoint manifest.
    // dark: #8601
    pub fn write_checkpoint(
        &self,
        destination: &mut File,
        binding: DedupCheckpointBinding,
        memory: &MemoryBudget,
        work: &mut impl FnMut(u64, u64) -> io::Result<()>,
    ) -> io::Result<blake3::Hash> {
        if !self.uses_paid_budget(memory) {
            return Err(invalid("dedup checkpoint source pool"));
        }
        // Include both the success rewind and the failure truncate/rewind.
        work(5, 0)?;
        let metadata = destination.metadata()?;
        if !metadata.is_file() || metadata.len() != 0 {
            return Err(invalid("dedup checkpoint needs an empty regular file"));
        }
        destination.rewind()?;

        let result = (|| {
            work(1, 3 * HEADER_BYTES as u64)?;
            let header = binding.header(self.slots.len() as u32);
            let mut hash = blake3::Hasher::new();
            hash.update(&header);
            destination.write_all(&header)?;
            let mut buffer = [0; BUFFER_BYTES];
            for slots in self.slots.chunks(SLOTS_PER_BUFFER) {
                let bytes = &mut buffer[..slots.len() * SLOT_BYTES];
                work(1 + slots.len() as u64, 3 * bytes.len() as u64)?;
                for (slot, record) in slots.iter().zip(bytes.chunks_exact_mut(SLOT_BYTES)) {
                    encode_slot(slot, record);
                }
                hash.update(bytes);
                destination.write_all(bytes)?;
            }
            destination.rewind()?;
            Ok(hash.finalize())
        })();
        if result.is_err() {
            destination.set_len(0)?;
            destination.rewind()?;
        }
        result
    }

    /// Load the exact image named by an authenticated manifest into a fresh
    /// paid index. A caller still qualifies the checkpoint and WAL before use.
    // dark: #8601
    pub fn read_checkpoint(
        source: &mut File,
        binding: DedupCheckpointBinding,
        expected: blake3::Hash,
        memory: &MemoryBudget,
        work: &mut impl FnMut(u64, u64) -> io::Result<()>,
    ) -> io::Result<Self> {
        work(3, 3 * HEADER_BYTES as u64)?;
        let metadata = source.metadata()?;
        if !metadata.is_file() || metadata.len() < HEADER_BYTES as u64 {
            return Err(invalid("dedup checkpoint file"));
        }
        source.rewind()?;
        let mut header = [0; HEADER_BYTES];
        source.read_exact(&mut header)?;
        let count = u32::from_le_bytes(header[76..].try_into().unwrap());
        let records = count as usize;
        if records > MAX_SESSIONS
            || metadata.len() != (HEADER_BYTES + records * SLOT_BYTES) as u64
            || header != binding.header(count)
        {
            return Err(invalid("dedup checkpoint binding or length"));
        }
        // Reserve and initialize only one index. Restored rows go straight into
        // the existing slot vector rather than a second snapshot allocation.
        work(1, (BUCKETS * size_of::<u32>()) as u64)?;
        let mut table = Self::new_paid(memory)?;
        let mut hash = blake3::Hasher::new();
        hash.update(&header);
        let mut buffer = [0; BUFFER_BYTES];
        let mut remaining = records;
        while remaining != 0 {
            let slots = remaining.min(SLOTS_PER_BUFFER);
            let bytes = &mut buffer[..slots * SLOT_BYTES];
            work(1 + slots as u64, 3 * bytes.len() as u64)?;
            source.read_exact(bytes)?;
            hash.update(bytes);
            for record in bytes.chunks_exact(SLOT_BYTES) {
                let slot = decode_slot(record);
                if slot.last_seq == 0 {
                    return Err(invalid("dedup checkpoint zero sequence"));
                }
                let bucket =
                    table.bucket_metered(&slot.actor_key_digest, slot.session_epoch, work)?;
                if table.buckets[bucket] != 0 {
                    return Err(invalid("dedup checkpoint duplicate session"));
                }
                work(1, (2 * SLOT_BYTES + size_of::<u32>()) as u64)?;
                table.slots.push(slot);
                table.buckets[bucket] = table.slots.len() as u32;
            }
            remaining -= slots;
        }
        work(1, 1)?;
        if source.read(&mut [0])? != 0 || hash.finalize() != expected {
            return Err(invalid("dedup checkpoint digest or trailing bytes"));
        }
        Ok(table)
    }
}

fn encode_slot(slot: &DedupSlot64, record: &mut [u8]) {
    record[..8].copy_from_slice(&slot.last_seq.to_le_bytes());
    record[8..12].copy_from_slice(&slot.session_epoch.to_le_bytes());
    record[12..14].copy_from_slice(&slot.outcome_code.to_le_bytes());
    record[14..16].copy_from_slice(&slot.last_active_window.to_le_bytes());
    record[16..32].copy_from_slice(&slot.actor_key_digest);
    record[32..].copy_from_slice(&slot.receipt_hash);
}

fn decode_slot(record: &[u8]) -> DedupSlot64 {
    DedupSlot64 {
        last_seq: u64::from_le_bytes(record[..8].try_into().unwrap()),
        session_epoch: u32::from_le_bytes(record[8..12].try_into().unwrap()),
        outcome_code: u16::from_le_bytes(record[12..14].try_into().unwrap()),
        last_active_window: u16::from_le_bytes(record[14..16].try_into().unwrap()),
        actor_key_digest: record[16..32].try_into().unwrap(),
        receipt_hash: record[32..].try_into().unwrap(),
    }
}

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

#[cfg(test)]
#[path = "dedup_checkpoint_tests.rs"]
mod tests;
