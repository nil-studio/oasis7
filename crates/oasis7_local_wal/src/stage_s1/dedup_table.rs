//! Bounded session watermarks. Publication happens only after WAL durability.
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation, ReservedValue};

#[path = "dedup_checkpoint.rs"]
mod checkpoint;
pub use checkpoint::DedupCheckpointBinding;
const MAX_SESSIONS: usize = 200_000;
const BUCKETS: usize = 262_144;
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DedupSlot64 {
    pub last_seq: u64,
    pub session_epoch: u32,
    pub outcome_code: u16,
    pub last_active_window: u16,
    pub actor_key_digest: [u8; 16],
    pub receipt_hash: [u8; 32],
}
const _: () = assert!(core::mem::size_of::<DedupSlot64>() == 64);
#[derive(Debug, PartialEq, Eq)]
pub enum SequenceDecision {
    Execute,
    Cached(DedupSlot64),
    GapDetected { expected: u64 },
    StaleSequence,
    Exhausted,
}
pub struct DedupTable {
    slots: Vec<DedupSlot64>,
    buckets: Box<[u32]>,
    allocation: Option<MemoryReservation>,
}
impl Default for DedupTable {
    fn default() -> Self {
        Self::new()
    }
}
impl DedupTable {
    pub fn new() -> Self {
        Self {
            slots: Vec::with_capacity(MAX_SESSIONS),
            buckets: vec![0; BUCKETS].into_boxed_slice(),
            allocation: None,
        }
    }
    pub fn slots(&self) -> &[DedupSlot64] {
        &self.slots
    }
    /// Rebuild a checkpoint's bounded index without accepting duplicate identities.
    pub fn restore(slots: &[DedupSlot64]) -> Result<Self, SequenceDecision> {
        if slots.len() > MAX_SESSIONS {
            return Err(SequenceDecision::Exhausted);
        }
        let mut table = Self::new();
        for slot in slots {
            if slot.last_seq == 0 {
                return Err(SequenceDecision::StaleSequence);
            }
            let bucket = table.bucket(&slot.actor_key_digest, slot.session_epoch);
            if table.buckets[bucket] != 0 {
                return Err(SequenceDecision::StaleSequence);
            }
            table.slots.push(*slot);
            table.buckets[bucket] = table.slots.len() as u32;
        }
        Ok(table)
    }
    fn bucket(&self, key: &[u8; 16], epoch: u32) -> usize {
        self.bucket_metered(key, epoch, &mut |_, _| Ok(()))
            .expect("infallible lookup work")
    }
    fn bucket_metered(
        &self,
        key: &[u8; 16],
        epoch: u32,
        work: &mut impl FnMut(u64, u64) -> std::io::Result<()>,
    ) -> std::io::Result<usize> {
        work(16, 20)?;
        let mut bucket = first_bucket(key, epoch);
        loop {
            work(1, 6 * std::mem::size_of::<DedupSlot64>() as u64 + 4)?;
            let index = self.buckets[bucket];
            if index == 0 {
                return Ok(bucket);
            }
            let slot = &self.slots[index as usize - 1];
            if slot.actor_key_digest == *key && slot.session_epoch == epoch {
                return Ok(bucket);
            }
            bucket = (bucket + 1) & (BUCKETS - 1);
        }
    }
    /// Read the latest installed result without guessing the client sequence.
    /// This is a watermark, not an authenticated historical receipt.
    // dark: #8601
    pub fn lookup_metered(
        &self,
        key: &[u8; 16],
        epoch: u32,
        work: &mut impl FnMut(u64, u64) -> std::io::Result<()>,
    ) -> std::io::Result<Option<DedupSlot64>> {
        let index = self.buckets[self.bucket_metered(key, epoch, work)?];
        Ok(index.checked_sub(1).map(|i| self.slots[i as usize]))
    }

    pub fn classify(&self, key: &[u8; 16], epoch: u32, seq: u64) -> SequenceDecision {
        let index = self.buckets[self.bucket(key, epoch)];
        self.classify_index(index, seq)
    }
    /// Same actual lookup with continuing per-probe work and cancellation.
    // dark: #8601
    pub fn classify_metered(
        &self,
        key: &[u8; 16],
        epoch: u32,
        seq: u64,
        work: &mut impl FnMut(u64, u64) -> std::io::Result<()>,
    ) -> std::io::Result<SequenceDecision> {
        let index = self.buckets[self.bucket_metered(key, epoch, work)?];
        Ok(self.classify_index(index, seq))
    }
    fn classify_index(&self, index: u32, seq: u64) -> SequenceDecision {
        let last = if index == 0 {
            0
        } else {
            self.slots[index as usize - 1].last_seq
        };
        if index != 0 && seq == last {
            return SequenceDecision::Cached(self.slots[index as usize - 1]);
        }
        let Some(expected) = last.checked_add(1) else {
            return SequenceDecision::Exhausted;
        };
        if seq == expected {
            if index == 0 && self.slots.len() == MAX_SESSIONS {
                return SequenceDecision::Exhausted;
            }
            SequenceDecision::Execute
        } else if seq > expected {
            SequenceDecision::GapDetected { expected }
        } else {
            SequenceDecision::StaleSequence
        }
    }
    /// Install only the next continuous durable result, including expired no-ops.
    pub fn publish(&mut self, slot: DedupSlot64) -> Result<(), SequenceDecision> {
        let decision = self.classify(&slot.actor_key_digest, slot.session_epoch, slot.last_seq);
        if decision != SequenceDecision::Execute {
            return Err(decision);
        }
        let bucket = self.bucket(&slot.actor_key_digest, slot.session_epoch);
        let index = self.buckets[bucket];
        if index == 0 {
            if self.slots.len() == MAX_SESSIONS {
                return Err(SequenceDecision::Exhausted);
            }
            self.slots.push(slot);
            self.buckets[bucket] = self.slots.len() as u32;
        } else {
            self.slots[index as usize - 1] = slot;
        }
        Ok(())
    }
    pub fn allocated_bytes(&self) -> usize {
        self.slots.capacity() * 64 + self.buckets.len() * 4
    }
}

fn first_bucket(key: &[u8; 16], epoch: u32) -> usize {
    let mut hash = u64::from(epoch);
    for byte in key {
        hash = hash.wrapping_mul(1099511628211) ^ u64::from(*byte);
    }
    hash as usize & (BUCKETS - 1)
}
#[derive(Clone, Copy)]
struct PreparedUpdate {
    slot: DedupSlot64,
    bucket: usize,
    index: usize,
}
/// Exclusive borrowing prevents the prevalidated locations from going stale.
// dark: #8601
pub struct PreparedDedupBatch<'a> {
    table: &'a mut DedupTable,
    updates: ReservedValue<Vec<PreparedUpdate>>,
}
impl DedupTable {
    /// Existing fixed table layout, admitted from the actual parent budget.
    pub const fn allocation_bytes() -> usize {
        MAX_SESSIONS * 64 + BUCKETS * 4
    }
    // dark: #8601
    pub fn new_paid(memory: &MemoryBudget) -> std::io::Result<Self> {
        let fee = memory
            .reserve(Self::allocation_bytes(), MemoryClass::Ordinary)
            .map_err(std::io::Error::other)?;
        let mut table = Self::new();
        table.allocation = Some(fee);
        if table.slots.capacity() != MAX_SESSIONS || table.buckets.len() != BUCKETS {
            return Err(std::io::Error::other("dedup physical capacity"));
        }
        Ok(table)
    }
    /// Pre-CAS classification uses a durable table funded by its Host pool.
    // dark: #8601
    pub fn uses_paid_budget(&self, budget: &MemoryBudget) -> bool {
        self.allocation
            .as_ref()
            .is_some_and(|fee| fee.uses_budget(budget))
    }

    /// Preflight an ordered prefix using the table's original budget. Neither
    /// slots nor buckets change during preparation.
    // dark: #8601
    pub fn prepare_publish_batch<'a>(
        &'a mut self,
        slots: &[DedupSlot64],
        memory: &MemoryBudget,
        work: &mut impl FnMut(u64, u64) -> std::io::Result<()>,
    ) -> std::io::Result<PreparedDedupBatch<'a>> {
        let updates = self.plan_updates(slots, |slot| *slot, memory, work)?;
        Ok(PreparedDedupBatch {
            table: self,
            updates,
        })
    }
    /// Check aggregate capacity, collisions and all sequences before CAS.
    /// No receipt is supplied and no install handle can escape.
    pub fn preflight_sequences<T>(
        &self,
        originals: &[T],
        mut sequence: impl FnMut(&T) -> ([u8; 16], u32, u64),
        memory: &MemoryBudget,
        work: &mut impl FnMut(u64, u64) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        let updates = self.plan_updates(
            originals,
            |row| {
                let (actor_key_digest, session_epoch, last_seq) = sequence(row);
                DedupSlot64 {
                    actor_key_digest,
                    session_epoch,
                    last_seq,
                    outcome_code: 0,
                    last_active_window: 0,
                    receipt_hash: [0; 32],
                }
            },
            memory,
            work,
        )?;
        drop(updates);
        Ok(())
    }
    fn plan_updates<T>(
        &self,
        slots: &[T],
        mut read: impl FnMut(&T) -> DedupSlot64,
        memory: &MemoryBudget,
        work: &mut impl FnMut(u64, u64) -> std::io::Result<()>,
    ) -> std::io::Result<ReservedValue<Vec<PreparedUpdate>>> {
        use std::io;
        if slots.len() > 128 || !self.uses_paid_budget(memory) {
            return Err(io::Error::other("dedup preparation bound/unpaid table"));
        }
        let fee = memory
            .reserve(
                slots.len() * std::mem::size_of::<PreparedUpdate>(),
                MemoryClass::Ordinary,
            )
            .map_err(io::Error::other)?;
        let mut updates: Vec<PreparedUpdate> = Vec::with_capacity(slots.len());
        if updates.capacity() != slots.len() {
            return Err(io::Error::other("dedup update capacity"));
        }
        let mut count = self.slots.len();
        for source in slots {
            let slot = read(source);
            work(16, 20)?;
            let mut bucket = first_bucket(&slot.actor_key_digest, slot.session_epoch);
            let (index, last, is_new) = loop {
                work(
                    1 + updates.len() as u64,
                    6 * std::mem::size_of::<DedupSlot64>() as u64
                        + 4
                        + 2 * updates.len() as u64 * std::mem::size_of::<PreparedUpdate>() as u64,
                )?;
                if let Some(ready) = updates.iter().rev().find(|ready| ready.bucket == bucket) {
                    if ready.slot.actor_key_digest == slot.actor_key_digest
                        && ready.slot.session_epoch == slot.session_epoch
                    {
                        break (ready.index, ready.slot.last_seq, false);
                    }
                } else {
                    let stored = self.buckets[bucket];
                    if stored == 0 {
                        break (count, 0, true);
                    }
                    let existing = self.slots[stored as usize - 1];
                    if existing.actor_key_digest == slot.actor_key_digest
                        && existing.session_epoch == slot.session_epoch
                    {
                        break (stored as usize - 1, existing.last_seq, false);
                    }
                }
                bucket = (bucket + 1) & (BUCKETS - 1);
            };
            if Some(slot.last_seq) != last.checked_add(1) || is_new && count == MAX_SESSIONS {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "dedup ordered prefix/capacity",
                ));
            }
            if is_new {
                count += 1;
            }
            // Debit the later no-fail slot/bucket installation now as well.
            work(1, 2 * std::mem::size_of::<DedupSlot64>() as u64 + 4)?;
            updates.push(PreparedUpdate {
                slot,
                bucket,
                index,
            });
        }
        Ok(fee.retain(updates))
    }
}
impl PreparedDedupBatch<'_> {
    /// While publication is held, a replay consumer may inspect only the
    /// unchanged prefix, never the pending receipt slots.
    pub fn parent_table(&self) -> &DedupTable {
        self.table
    }

    /// After actual durability only. All indexes and allocations were prepared.
    pub fn install(self) {
        for update in self.updates.iter() {
            if update.index == self.table.slots.len() {
                self.table.slots.push(update.slot);
            } else {
                self.table.slots[update.index] = update.slot;
            }
            self.table.buckets[update.bucket] = (update.index + 1) as u32;
        }
    }
}

#[cfg(test)]
#[path = "dedup_prepared_tests.rs"]
mod prepared_tests;
