//! Bounded session watermarks. Publication happens only after WAL durability.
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
        let mut hash = u64::from(epoch);
        for byte in key {
            hash = hash.wrapping_mul(1099511628211) ^ u64::from(*byte);
        }
        let mut bucket = hash as usize & (BUCKETS - 1);
        loop {
            let index = self.buckets[bucket];
            if index == 0 {
                return bucket;
            }
            let slot = &self.slots[index as usize - 1];
            if slot.actor_key_digest == *key && slot.session_epoch == epoch {
                return bucket;
            }
            bucket = (bucket + 1) & (BUCKETS - 1);
        }
    }
    pub fn latest(&self, key: &[u8; 16], epoch: u32) -> Option<DedupSlot64> {
        let index = self.buckets[self.bucket(key, epoch)];
        if index == 0 {
            None
        } else {
            Some(self.slots[index as usize - 1])
        }
    }
    pub fn classify(&self, key: &[u8; 16], epoch: u32, seq: u64) -> SequenceDecision {
        let index = self.buckets[self.bucket(key, epoch)];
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
