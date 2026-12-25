//! Private retained queue candidate, extracted from Main Token admission.
//! Dark #8337: no live queue uses this owner yet.
use super::{Work, add, charge, mul};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation, ReservedValue};
use oasis7_wasm_abi::{
    CanonicalCborAllocator, CanonicalCborStreamError as WorkError, CanonicalCborWorkV1,
};
use std::cell::RefCell;

// Work for both passes is prepaid. Poll inside serialization as Vec<u8>
// may produce many tiny writes, while a string can arrive in one large write.
struct ProposalWriter<'a, 'b, W> {
    source: &'a Work<'b>,
    inner: W,
    bytes: usize,
    refusal: Option<WorkError>,
}
impl<W: std::io::Write> std::io::Write for ProposalWriter<'_, '_, W> {
    fn write(&mut self, mut buf: &[u8]) -> std::io::Result<usize> {
        let len = buf.len();
        while !buf.is_empty() {
            let remaining = 8192 - self.bytes % 8192;
            if remaining == 8192
                && let Err(err) = self.source.charge_work(1, 0)
            {
                self.refusal = Some(err);
                return Err(std::io::ErrorKind::Other.into());
            }
            let take = remaining.min(buf.len());
            if self.bytes + take > oasis7_bft_protocol::BFT_MAX_ACTIONS_CBOR_BYTES_V1 {
                return Err(std::io::ErrorKind::InvalidData.into());
            }
            self.inner.write_all(&buf[..take])?;
            self.bytes += take;
            buf = &buf[take..];
        }
        Ok(len)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}
struct BoundedOutput<'a>(&'a mut Vec<u8>, usize);
impl std::io::Write for BoundedOutput<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if buf.len() > self.1 - self.0.len() {
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
fn proposal_pass<T: serde::Serialize>(
    source: &Work<'_>,
    value: &T,
    inner: impl std::io::Write,
) -> Result<usize, WorkError> {
    let mut writer = ProposalWriter {
        source,
        inner,
        bytes: 0,
        refusal: None,
    };
    if serde_cbor::to_writer(&mut writer, value).is_err() {
        return Err(writer
            .refusal
            .unwrap_or(WorkError::Invalid("proposal wire encoding")));
    }
    Ok(writer.bytes)
}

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

/// The local producer selects one qualification path. Never retry a refused
/// original with a different decoder or infer trusted context from its bytes.
pub(super) enum LocalOriginal<'a> {
    MainToken,
    Cleanup { local_genesis: &'a str },
    SignedAgent { local_genesis: &'a str },
}

#[derive(Debug)]
pub(super) enum LocalRefusal {
    MainToken(super::QualificationError),
    Cleanup(super::cleanup_qualification::Refusal),
    SignedAgent(super::paid_original::signed_agent::SignedAgentRefusal),
    Pending(WorkError),
}

impl PaidPendingOwnerV1 {
    /// Dark candidate only. True inserts, false consumes an exact duplicate.
    /// On refusal the temporary action drops and the caller still owns raw.
    /// No stateful service permission or live queue receipt is issued here.
    pub(super) fn admit_local_original(
        &mut self,
        node: &super::NodeRuntime,
        route: LocalOriginal<'_>,
        action_id: u64,
        raw: &ReservedValue<Vec<u8>>,
        work: &mut CanonicalCborWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<bool, LocalRefusal> {
        if !raw.uses_budget(&self.pool) {
            return Err(LocalRefusal::Pending(WorkError::Invalid(
                "foreign Node pending input",
            )));
        }
        let entry = match route {
            LocalOriginal::MainToken => node
                .prepare_paid_main_token_original_v1(action_id, raw, work, cancelled)
                .map_err(LocalRefusal::MainToken)?,
            LocalOriginal::Cleanup { local_genesis } => node
                .prepare_paid_cleanup_original_v1(action_id, raw, local_genesis, work, cancelled)
                .map_err(LocalRefusal::Cleanup)?,
            LocalOriginal::SignedAgent { local_genesis } => node
                .prepare_paid_signed_agent_original_v1(
                    action_id,
                    raw,
                    local_genesis,
                    work,
                    cancelled,
                )
                .map_err(LocalRefusal::SignedAgent)?,
        };
        self.admit_bft(&mut Some(entry), work, cancelled)
            .map_err(LocalRefusal::Pending)
    }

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
        use crate::node_runtime_core::bft_action_validation::{QueueIdStatus, classify_queue_id};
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

    /// #8337 Structural wire qualification only. The caller must independently
    /// establish parent eligibility. Never remove entries while proposing.
    pub(super) fn encode_proposal_window(
        &self,
        limit: usize,
        work: &mut CanonicalCborWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<ReservedValue<Vec<u8>>, WorkError> {
        self.encode_window(limit, false, work, cancelled)
    }

    fn encode_window(
        &self,
        limit: usize,
        require_all: bool,
        work: &mut CanonicalCborWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<ReservedValue<Vec<u8>>, WorkError> {
        use oasis7_consensus::formal_bft_payload_v3::BFT_PRIVATE_ACTIONS_MAX_COUNT_V3;
        let source = Work {
            memory: &self.pool,
            counters: RefCell::new(work),
            cancelled: RefCell::new(cancelled),
        };
        let n = self.len();
        let limit = limit.min(BFT_PRIVATE_ACTIONS_MAX_COUNT_V3);
        if limit == 0 || n == 0 {
            return Err(WorkError::Invalid("empty proposal window"));
        }
        // Only references are sorted. Duplicate IDs cannot be resolved by
        // reordering, even when one would fall outside this proposal.
        let slots = mul(n, std::mem::size_of::<&crate::NodeConsensusAction>())?;
        let _index = source.reserve(slots)?;
        charge(
            &source,
            mul(n, add(4, mul(4, n.ilog2() as usize)?)?)?,
            slots,
        )?;
        let mut ordered: Vec<&crate::NodeConsensusAction> =
            crate::consensus_support::selection_buffer(n)
                .map_err(|_| WorkError::ResourceLimited("proposal references"))?;
        ordered.extend(self.originals());
        ordered.sort_unstable_by_key(|a| a.action_id);
        if ordered[0].action_id == 0
            || ordered
                .windows(2)
                .any(|pair| pair[0].action_id == pair[1].action_id)
        {
            return Err(WorkError::Invalid("invalid proposal IDs"));
        }
        // Prepay the bounded count pass, including the first item that
        // might not fit. The existing selector owns the exact CBOR limits.
        let (count, size) = crate::node_bft_v3_runtime::prefix_layout_by(
            ordered.iter().copied(),
            limit,
            |action| {
                let fields = add(action.submitter_player_id.len(), action.payload_hash.len())?;
                charge(&source, 8, add(fields, 128)?)?;
                for chunk in action.payload_cbor.chunks(8192) {
                    charge(&source, chunk.len(), mul(2, chunk.len())?)?;
                }
                proposal_pass(&source, action, std::io::sink())
            },
            || WorkError::Invalid("proposal wire size"),
        )?;
        if count == 0 {
            return Err(WorkError::Invalid("no proposal action fits"));
        }
        if require_all && count != n {
            return Err(WorkError::ResourceLimited("incomplete signed proposal"));
        }
        charge(&source, add(count, size)?, mul(2, size)?)?;
        let fee = source.reserve(size)?;
        let mut bytes = crate::consensus_support::selection_buffer(size)
            .map_err(|_| WorkError::ResourceLimited("proposal wire allocation"))?;
        // Capacity is reserved exactly. Append directly without a separate
        // zero-fill pass. Never grow beyond the paid length.
        let written = proposal_pass(&source, &&ordered[..count], BoundedOutput(&mut bytes, size))?;
        if written != size {
            return Err(WorkError::Invalid("proposal wire length"));
        }
        source.charge_work(1, 0)?;
        Ok(fee.retain(bytes))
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

    // Qualification only: the caller has separately admitted and validated
    // the bound input. Keep the old owner live until the caller commits its
    // surrounding startup transaction. No codec or authority check here.
    pub(super) fn replace_reserved_input(
        &mut self,
        replacement: &mut Option<ReservedValue<crate::NodeConsensusAction>>,
        work: &mut CanonicalCborWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<ReservedValue<crate::NodeConsensusAction>, WorkError> {
        use crate::{REPLICATED_EXECUTION_INPUT_ACTION_ID, REPLICATED_EXECUTION_INPUT_SUBMITTER};
        let source = Work {
            memory: &self.pool,
            counters: RefCell::new(work),
            cancelled: RefCell::new(cancelled),
        };
        let reserved = |action: &crate::NodeConsensusAction| {
            action.action_id == REPLICATED_EXECUTION_INPUT_ACTION_ID
                && action.submitter_player_id == REPLICATED_EXECUTION_INPUT_SUBMITTER
        };
        let candidate = replacement
            .as_ref()
            .ok_or(WorkError::Invalid("missing replacement input owner"))?;
        charge(&source, 1, REPLICATED_EXECUTION_INPUT_SUBMITTER.len())?;
        if !self.valid_entry(candidate) || !reserved(candidate) {
            return Err(WorkError::Invalid("invalid replacement input owner"));
        }
        let mut index = None;
        for (position, entry) in self.entries.iter().enumerate() {
            charge(&source, 1, REPLICATED_EXECUTION_INPUT_SUBMITTER.len())?;
            if reserved(entry) && index.replace(position).is_some() {
                return Err(WorkError::Invalid("multiple reserved input owners"));
            }
        }
        let index = index.ok_or(WorkError::Invalid("missing reserved input owner"))?;
        let next_bytes = self
            .payload_bytes
            .checked_sub(self.entries[index].payload_cbor.len())
            .and_then(|bytes| bytes.checked_add(candidate.payload_cbor.len()))
            .filter(|&bytes| bytes <= self.max_payload_bytes)
            .ok_or(WorkError::ResourceLimited("replacement input capacity"))?;
        source.charge_work(1, 0)?;
        let old = std::mem::replace(
            self.entries[index].as_mut(),
            replacement.take().expect("validated replacement owner"),
        );
        self.payload_bytes = next_bytes;
        Ok(old)
    }

    pub(super) fn pop(&mut self) -> Option<ReservedValue<crate::NodeConsensusAction>> {
        let entry = self.entries.pop_front()?;
        self.payload_bytes -= entry.payload_cbor.len();
        Some(*entry)
    }
}

impl super::NodeRuntime {
    // Dark structural qualification. The caller selects an eligible batch and
    // supplies IDs. No parent policy, live queue mutation or execution authority.
    fn qualify_signed_proposal(
        &self,
        local_genesis: &str,
        first_id: u64,
        inputs: &[ReservedValue<Vec<u8>>],
        work: &mut CanonicalCborWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<ReservedValue<Vec<u8>>, LocalRefusal> {
        use oasis7_consensus::formal_bft_payload_v3::BFT_PRIVATE_ACTIONS_MAX_COUNT_V3;
        let n = inputs.len();
        if n == 0
            || n > self
                .config
                .max_pending_consensus_actions
                .min(BFT_PRIVATE_ACTIONS_MAX_COUNT_V3)
        {
            return Err(LocalRefusal::Pending(WorkError::Invalid(
                "signed proposal count",
            )));
        }
        // u64::MAX is the bootstrap action. No range may contain it.
        if first_id == 0 || first_id.checked_add(n as u64).is_none() {
            return Err(LocalRefusal::Pending(WorkError::Invalid(
                "signed proposal ID range",
            )));
        }
        // Reject an ineligible tail before allocating the deque or verifying
        // any signatures. Inputs remain borrowed through encoding.
        {
            let source = Work {
                memory: &self.memory_budget,
                counters: RefCell::new(work),
                cancelled: RefCell::new(cancelled),
            };
            let mut remaining = self.config.max_pending_consensus_action_queue_bytes;
            for raw in inputs {
                charge(&source, 1, 0).map_err(LocalRefusal::Pending)?;
                if !raw.uses_budget(&self.memory_budget) {
                    return Err(LocalRefusal::Pending(WorkError::Invalid(
                        "foreign Node pending input",
                    )));
                }
                if raw.len() > self.config.max_consensus_action_payload_bytes
                    || raw.len() > remaining
                {
                    return Err(LocalRefusal::Pending(WorkError::ResourceLimited(
                        "signed proposal payload",
                    )));
                }
                remaining -= raw.len();
            }
        }
        let mut pending = PaidPendingOwnerV1::new(
            &self.memory_budget,
            n,
            self.config.max_pending_consensus_action_queue_bytes,
        )
        .map_err(LocalRefusal::Pending)?;
        for (index, raw) in inputs.iter().enumerate() {
            // A fresh queue with checked consecutive IDs cannot contain
            // duplicates. Arbitrary BFT arrivals still use admit_bft.
            let id = first_id + index as u64;
            let entry = self
                .prepare_paid_signed_agent_original_v1(id, raw, local_genesis, work, cancelled)
                .map_err(LocalRefusal::SignedAgent)?;
            let source = Work {
                memory: &self.memory_budget,
                counters: RefCell::new(work),
                cancelled: RefCell::new(cancelled),
            };
            charge(&source, 1, 0).map_err(LocalRefusal::Pending)?;
            pending.try_push(entry).map_err(|_| {
                LocalRefusal::Pending(WorkError::ResourceLimited("Node pending queue capacity"))
            })?;
        }
        pending
            .encode_window(n, true, work, cancelled)
            .map_err(LocalRefusal::Pending)
    }
}

// #8337 Host qualification only. Return the actual dequeued owner so the
// producer can drop its buffer and independently check bytes and charges.
#[cfg(feature = "test-hooks")]
impl super::NodeRuntime {
    /// Exercise the candidate owner without touching the live queue or issuing a receipt.
    pub fn signed_proposal_for_test(
        &self,
        local_genesis: &str,
        first_id: u64,
        inputs: &[ReservedValue<Vec<u8>>],
        work: &mut CanonicalCborWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<ReservedValue<Vec<u8>>, &'static str> {
        use super::paid_original::signed_agent::SignedAgentRefusal;
        self.qualify_signed_proposal(local_genesis, first_id, inputs, work, cancelled)
            .map_err(|error| match error {
                LocalRefusal::SignedAgent(SignedAgentRefusal::Correlation) => "correlation",
                LocalRefusal::SignedAgent(_) => "signed agent",
                _ => "pending",
            })
    }

    pub fn pending_main_token_for_test(
        &self,
        raw: &ReservedValue<Vec<u8>>,
        work: &mut CanonicalCborWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<ReservedValue<crate::NodeConsensusAction>, &'static str> {
        self.pending_original_for_test(LocalOriginal::MainToken, raw, work, cancelled)
    }

    pub fn pending_cleanup_for_test(
        &self,
        local_genesis: &str,
        raw: &ReservedValue<Vec<u8>>,
        work: &mut CanonicalCborWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<ReservedValue<crate::NodeConsensusAction>, &'static str> {
        self.pending_original_for_test(
            LocalOriginal::Cleanup { local_genesis },
            raw,
            work,
            cancelled,
        )
    }

    pub fn pending_signed_agent_for_test(
        &self,
        local_genesis: &str,
        raw: &ReservedValue<Vec<u8>>,
        work: &mut CanonicalCborWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<ReservedValue<crate::NodeConsensusAction>, &'static str> {
        self.pending_original_for_test(
            LocalOriginal::SignedAgent { local_genesis },
            raw,
            work,
            cancelled,
        )
    }

    fn pending_original_for_test(
        &self,
        route: LocalOriginal<'_>,
        raw: &ReservedValue<Vec<u8>>,
        work: &mut CanonicalCborWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<ReservedValue<crate::NodeConsensusAction>, &'static str> {
        use super::cleanup_qualification::Refusal;
        use super::paid_original::signed_agent::SignedAgentRefusal;
        let mut pending = PaidPendingOwnerV1::new(
            &self.memory_budget,
            1,
            self.config.max_consensus_action_payload_bytes,
        )
        .map_err(|_| "backing")?;
        let inserted = pending
            .admit_local_original(self, route, 1, raw, work, cancelled)
            .map_err(|error| match error {
                LocalRefusal::SignedAgent(SignedAgentRefusal::Decode(
                    super::DecodeError::Memory,
                )) => "decode memory",
                LocalRefusal::SignedAgent(SignedAgentRefusal::Decode(_)) => "decode",
                LocalRefusal::SignedAgent(SignedAgentRefusal::Unsupported) => "unsupported",
                LocalRefusal::SignedAgent(SignedAgentRefusal::Correlation) => "correlation",
                LocalRefusal::SignedAgent(_) => "signed agent",
                LocalRefusal::MainToken(_) => "main token",
                LocalRefusal::Cleanup(Refusal::LocalIdentity) => "local identity",
                LocalRefusal::Cleanup(Refusal::Owner(_)) => "owner",
                LocalRefusal::Cleanup(Refusal::MissingHook) => "missing hook",
                LocalRefusal::Cleanup(_) => "cleanup",
                LocalRefusal::Pending(_) => "pending",
            })?;
        if !inserted {
            return Err("unexpected duplicate");
        }
        pending.pop().ok_or("missing paid original")
    }
}

#[cfg(test)]
mod proposal_tests {
    use super::*;
    use oasis7_consensus::formal_bft_payload_v3::decode_private_actions_v3;

    #[test]
    fn paid_proposal_cancels_inside_both_cbor_passes_and_retries_exactly() {
        let pool = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut pending = PaidPendingOwnerV1::new(&pool, 1, 1 << 20).unwrap();
        let action =
            crate::NodeConsensusAction::from_payload(1, "agent", vec![255; 16384]).unwrap();
        let expected = serde_cbor::to_vec(&[&action]).unwrap();
        let fee = pool.reserve(32768, MemoryClass::Ordinary).unwrap();
        pending.try_push(fee.retain(action)).unwrap();
        let held = pool.used();
        let mut work = CanonicalCborWorkV1 {
            visits_remaining: 10_000_000,
            bytes_remaining: 1 << 28,
            max_depth: 64,
            max_map_keys: 4096,
            max_key_bytes: 4096,
        };
        // Interrupt the actual size pass after a full output block.
        let mut polls = 0;
        {
            let mut cancel = || {
                polls += 1;
                polls == 2
            };
            let source = Work {
                memory: &pool,
                counters: RefCell::new(&mut work),
                cancelled: RefCell::new(&mut cancel),
            };
            assert!(matches!(
                proposal_pass(
                    &source,
                    pending.originals().next().unwrap(),
                    std::io::sink()
                ),
                Err(WorkError::Cancelled)
            ));
        }
        assert_eq!(polls, 2);
        // Observe the wire reservation to distinguish emission from sizing.
        let mut writes = 0;
        assert!(matches!(
            pending.encode_proposal_window(1, &mut work, &mut || {
                if pool.used() >= held + expected.len() {
                    writes += 1;
                }
                writes == 2
            }),
            Err(WorkError::Cancelled)
        ));
        assert_eq!(writes, 2);
        assert_eq!(pool.used(), held);
        let wire = pending
            .encode_proposal_window(1, &mut work, &mut || false)
            .unwrap();
        assert_eq!(wire.as_slice(), expected.as_slice());
        assert_eq!(pool.used(), held + expected.len());
        drop(wire);
        drop(pending);
        assert_eq!(pool.used(), 0);
    }

    #[test]
    fn borrowed_window_orders_without_mutation_and_rejects_duplicate_ids() {
        let pool = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut pending = PaidPendingOwnerV1::new(&pool, 258, 1 << 20).unwrap();
        let make = |id| {
            let fee = pool.reserve(512, MemoryClass::Ordinary).unwrap();
            fee.retain(
                crate::NodeConsensusAction::from_payload(id, "agent", vec![255; 16]).unwrap(),
            )
        };
        for id in (1..=257).rev() {
            pending.try_push(make(id)).unwrap();
        }
        let first = pending.originals().next().unwrap().payload_cbor.as_ptr();
        let held = pool.used();
        let mut work = CanonicalCborWorkV1 {
            visits_remaining: 0,
            bytes_remaining: 1 << 28,
            max_depth: 64,
            max_map_keys: 4096,
            max_key_bytes: 4096,
        };
        assert!(matches!(
            pending.encode_proposal_window(1, &mut work, &mut || false),
            Err(WorkError::ResourceLimited(_))
        ));
        assert_eq!(pool.used(), held);
        work.visits_remaining = 10_000_000;
        assert!(matches!(
            pending.encode_window(256, true, &mut work, &mut || false),
            Err(WorkError::ResourceLimited("incomplete signed proposal"))
        ));
        assert_eq!(pool.used(), held);
        for count in [1, 23, 24, 255, 256] {
            let encoded = pending
                .encode_proposal_window(count, &mut work, &mut || false)
                .unwrap();
            let decoded = decode_private_actions_v3(&encoded).unwrap();
            assert_eq!(decoded.len(), count);
            assert!(decoded.iter().map(|a| a.action_id).eq(1..=count as u64));
            assert_eq!(pool.used(), held + encoded.len());
        }
        assert_eq!(pool.used(), held);
        assert_eq!(
            pending.originals().next().unwrap().payload_cbor.as_ptr(),
            first
        );
        assert!(pending.originals().map(|a| a.action_id).eq((1..=257).rev()));
        pending.try_push(make(257)).unwrap();
        assert!(matches!(
            pending.encode_proposal_window(1, &mut work, &mut || false),
            Err(WorkError::Invalid(_))
        ));
        assert_eq!(pending.len(), 258);
        drop(pending);
        assert_eq!(pool.used(), 0);
    }
}
