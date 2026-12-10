//! Private retained queue candidate, extracted from Main Token admission.
//! Dark #8337: no live queue uses this owner yet.
use super::{Work, add, charge, mul};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation, ReservedValue};
use oasis7_wasm_abi::{
    CanonicalCborAllocator, CanonicalCborStreamError as WorkError, CanonicalCborWorkV1,
};
use std::cell::RefCell;

// Private owner qualification only. The pointer backing has its own fee;
// each boxed entry moves the already paid wrapper and its original children.
// No live queue or stateful admission uses this candidate yet.
pub(super) struct PaidPendingOwnerV1 {
    entries: std::collections::VecDeque<Box<ReservedValue<crate::NodeConsensusAction>>>,
    capacity: usize,
    max_payload_bytes: usize,
    payload_bytes: usize,
    pool: MemoryBudget,
    _backing: MemoryReservation,
}

impl PaidPendingOwnerV1 {
    pub(super) fn new(
        pool: &MemoryBudget,
        capacity: usize,
        max_payload_bytes: usize,
    ) -> Result<Self, WorkError> {
        let bytes = mul(
            capacity,
            std::mem::size_of::<Box<ReservedValue<crate::NodeConsensusAction>>>(),
        )?;
        let fee = pool
            .reserve(bytes, MemoryClass::Ordinary)
            .map_err(|_| WorkError::ResourceLimited("Node paid pending backing"))?;
        let mut entries = std::collections::VecDeque::new();
        entries
            .try_reserve_exact(capacity)
            .map_err(|_| WorkError::ResourceLimited("Node paid pending allocation"))?;
        if entries.capacity() != capacity {
            return Err(WorkError::ResourceLimited("Node paid pending capacity"));
        }
        Ok(Self {
            entries,
            capacity,
            max_payload_bytes,
            payload_bytes: 0,
            pool: pool.clone(),
            _backing: fee,
        })
    }

    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(super) fn payload_bytes(&self) -> usize {
        self.payload_bytes
    }

    // Only shared views cross the owner boundary: callers cannot mutate a
    // retained entry or change the backing without admission.
    pub(super) fn originals(
        &self,
    ) -> impl ExactSizeIterator<Item = &crate::NodeConsensusAction> + Clone {
        self.entries.iter().map(|entry| &***entry)
    }

    fn valid_entry(&self, entry: &ReservedValue<crate::NodeConsensusAction>) -> bool {
        let required = add(
            std::mem::size_of::<ReservedValue<crate::NodeConsensusAction>>(),
            entry.payload_cbor.capacity(),
        )
        .and_then(|n| add(n, entry.submitter_player_id.capacity()))
        .and_then(|n| add(n, entry.payload_hash.capacity()));
        entry.uses_budget(&self.pool) && required.is_ok_and(|n| entry.reserved_bytes() >= n)
    }

    // Storage admission alone does not establish authorization.
    pub(super) fn try_push(
        &mut self,
        entry: ReservedValue<crate::NodeConsensusAction>,
    ) -> Result<(), ReservedValue<crate::NodeConsensusAction>> {
        let Some(next) = self.payload_bytes.checked_add(entry.payload_cbor.len()) else {
            return Err(entry);
        };
        if self.entries.len() == self.capacity
            || next > self.max_payload_bytes
            || !self.valid_entry(&entry)
        {
            return Err(entry);
        }
        self.entries.push_back(Box::new(entry));
        self.payload_bytes = next;
        Ok(())
    }

    // The caller still owns the complete candidate on every refusal. As in
    // the live BFT queue, exact duplicates succeed before capacity checks.
    pub(super) fn admit_bft(
        &mut self,
        candidate: &mut Option<ReservedValue<crate::NodeConsensusAction>>,
        work: &mut CanonicalCborWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<bool, WorkError> {
        use super::super::super::bft_action_validation::{QueueIdStatus, classify_queue_id};
        let entry = candidate
            .as_ref()
            .ok_or(WorkError::Invalid("missing Node pending owner"))?;
        if !self.valid_entry(entry) {
            return Err(WorkError::Invalid("foreign or short Node pending owner"));
        }
        let source = Work {
            memory: &self.pool,
            counters: RefCell::new(work),
            cancelled: RefCell::new(cancelled),
        };
        // Conservatively charge all inspected record bytes before comparing.
        // No error message allocates from the compared records.
        let entry_bytes = add(
            add(entry.payload_cbor.len(), entry.payload_hash.len())?,
            entry.submitter_player_id.len(),
        )?;
        for existing in &self.entries {
            let existing_bytes = add(
                add(existing.payload_cbor.len(), existing.payload_hash.len())?,
                existing.submitter_player_id.len(),
            )?;
            charge(&source, 2, add(entry_bytes, existing_bytes)?)?;
        }
        let status = classify_queue_id(self.originals(), entry);
        source.charge_work(1, 0)?;
        match status {
            QueueIdStatus::Conflict => Err(WorkError::Invalid("conflicting BFT queued action")),
            QueueIdStatus::Exact => {
                drop(candidate.take());
                Ok(false)
            }
            QueueIdStatus::New => {
                let entry = candidate.take().expect("validated pending owner");
                match self.try_push(entry) {
                    Ok(()) => Ok(true),
                    Err(entry) => {
                        *candidate = Some(entry);
                        Err(WorkError::ResourceLimited("Node pending queue capacity"))
                    }
                }
            }
        }
    }

    // Commit/recovery has already established authority. This private
    // candidate only retires exactly matching original queue entries.
    pub(super) fn retire_completed(
        &mut self,
        completed: &[crate::NodeConsensusAction],
        work: &mut CanonicalCborWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<(), WorkError> {
        use crate::node_runtime_batch_retention::pending_action_remains;
        let source = Work {
            memory: &self.pool,
            counters: RefCell::new(work),
            cancelled: RefCell::new(cancelled),
        };
        // Precharge the conservative full comparison bound before mutation.
        // A cancelled or exhausted operation retains all original owners.
        for entry in &self.entries {
            charge(&source, 1, 0)?;
            let entry_bytes = add(
                add(entry.payload_cbor.len(), entry.payload_hash.len())?,
                entry.submitter_player_id.len(),
            )?;
            for other in completed {
                let other_bytes = add(
                    add(other.payload_cbor.len(), other.payload_hash.len())?,
                    other.submitter_player_id.len(),
                )?;
                charge(&source, 2, add(entry_bytes, other_bytes)?)?;
            }
        }
        source.charge_work(1, 0)?;
        let mut removed_bytes = 0usize;
        self.entries.retain(|entry| {
            if pending_action_remains(entry, completed) {
                true
            } else {
                // The sum is bounded by the admitted queue payload count.
                removed_bytes += entry.payload_cbor.len();
                false
            }
        });
        self.payload_bytes -= removed_bytes;
        Ok(())
    }

    pub(super) fn pop(&mut self) -> Option<ReservedValue<crate::NodeConsensusAction>> {
        let entry = self.entries.pop_front()?;
        self.payload_bytes -= entry.payload_cbor.len();
        Some(*entry)
    }
}
