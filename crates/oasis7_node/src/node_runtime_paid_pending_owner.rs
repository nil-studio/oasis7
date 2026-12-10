//! Private retained queue candidate, extracted from Main Token admission.
//! Dark #8337: no live queue uses this owner yet.
use super::{Work, add, charge, mul};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation, ReservedValue};
use oasis7_wasm_abi::{
    CanonicalCborAllocator, CanonicalCborStreamError as WorkError, CanonicalCborWorkV1,
};
use std::cell::RefCell;

fn charge_comparison(
    source: &Work<'_>,
    left: &crate::NodeConsensusAction,
    right: &crate::NodeConsensusAction,
) -> Result<(), WorkError> {
    // Both live predicates short-circuit on the fixed-width ID. Charge
    // the two ID checks (preflight and actual comparison) for every pair.
    charge(source, 2, 0)?;
    if left.action_id == right.action_id {
        let bytes = |action: &crate::NodeConsensusAction| {
            add(
                add(action.payload_cbor.len(), action.payload_hash.len())?,
                action.submitter_player_id.len(),
            )
        };
        charge(source, 1, add(bytes(left)?, bytes(right)?)?)?;
    }
    Ok(())
}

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
        // Charge all ID probes, and record bytes only for matching IDs.
        for existing in self.originals() {
            charge_comparison(&source, existing, entry)?;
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
            for other in completed {
                charge_comparison(&source, entry, other)?;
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
