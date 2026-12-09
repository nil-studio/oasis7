//! Native qualification only: exact canonical raw owner, typed proof, and
//! Node controller policy under one continuing caller budget. No queue write,
//! consensus decision, execution admission or durable receipt is produced.
use super::validate_paid_controller_policy;
use crate::{NodeMainTokenControllerBindingConfig, NodeRuntime};
use oasis7_agent_api::world_action::Action;
use oasis7_client_api::{
    MainTokenActionAuthProof, VerifiedMainTokenActionAuth,
    consensus_action_wire::{
        ConsensusActionAuthEnvelope, ConsensusActionPayloadBody, decode_paid_native_catalog_v1,
    },
    runtime_action_auth::{
        PaidMainTokenAuthErrorV1, verify_main_token_runtime_action_auth_with_work_v1,
    },
};
use oasis7_proto::{
    budgeted_cbor::DecodeError,
    memory_budget::{MemoryBudget, MemoryClass, MemoryReservation, ReservedValue},
};
use oasis7_wasm_abi::{
    CanonicalCborAllocator, CanonicalCborStreamError as WorkError, CanonicalCborWorkV1,
    CapabilityCanonicalWorkV1,
};
use std::cell::{RefCell, RefMut};

#[derive(Debug)]
enum QualificationError {
    Decode(DecodeError),
    Work(WorkError),
    Proof(PaidMainTokenAuthErrorV1<MemoryReservation>),
    Policy(PolicyRefusal),
}

#[derive(Debug)]
struct PolicyRefusal {
    message: String,
    _fee: MemoryReservation,
}

struct Work<'a> {
    memory: &'a MemoryBudget,
    counters: RefCell<&'a mut CanonicalCborWorkV1>,
    cancelled: RefCell<&'a mut dyn FnMut() -> bool>,
}

impl CanonicalCborAllocator for Work<'_> {
    type Charge = MemoryReservation;

    fn reserve(&self, bytes: usize) -> Result<Self::Charge, WorkError> {
        self.charge_work(0, 0)?;
        self.memory
            .reserve(bytes, MemoryClass::Ordinary)
            .map_err(|_| WorkError::ResourceLimited("Node Main Token memory"))
    }

    fn charge_work(&self, visits: u64, bytes: u64) -> Result<(), WorkError> {
        if (self.cancelled.borrow_mut())() {
            return Err(WorkError::Cancelled);
        }
        let mut counters = self.counters.borrow_mut();
        let v = counters
            .visits_remaining
            .checked_sub(visits)
            .ok_or(WorkError::ResourceLimited("Node Main Token visits"))?;
        let b = counters
            .bytes_remaining
            .checked_sub(bytes)
            .ok_or(WorkError::ResourceLimited("Node Main Token bytes"))?;
        counters.visits_remaining = v;
        counters.bytes_remaining = b;
        Ok(())
    }
}

impl CapabilityCanonicalWorkV1 for Work<'_> {
    type Loan<'a>
        = RefMut<'a, CanonicalCborWorkV1>
    where
        Self: 'a;

    fn is_metered(&self) -> bool {
        true
    }

    fn loan_canonical_work(&self) -> Self::Loan<'_> {
        RefMut::map(self.counters.borrow_mut(), |counter| &mut **counter)
    }
}

fn overflow() -> WorkError {
    WorkError::ResourceLimited("Node Main Token policy layout/work")
}

fn add(a: usize, b: usize) -> Result<usize, WorkError> {
    a.checked_add(b).ok_or_else(overflow)
}

fn mul(a: usize, b: usize) -> Result<usize, WorkError> {
    a.checked_mul(b).ok_or_else(overflow)
}

fn charge(source: &Work<'_>, visits: usize, bytes: usize) -> Result<(), WorkError> {
    source.charge_work(
        u64::try_from(visits).map_err(|_| overflow())?,
        u64::try_from(bytes).map_err(|_| overflow())?,
    )
}

fn account_or_bucket(action: &Action) -> &str {
    match action {
        Action::DistributeMainTokenTreasury { bucket_id, .. } => bucket_id,
        Action::TopUpRestrictedStarterClaimLiveopsPool {
            controller_account_id,
            ..
        }
        | Action::UpdateRestrictedStarterClaimAdminRegistry {
            controller_account_id,
            ..
        } => controller_account_id,
        _ => "",
    }
}

/// The existing predicates use ordered maps and a borrowed-key BTreeSet.
/// Charge conservative comparison work before the policy call, and reserve
/// its tree backing plus bounded diagnostic String growth before allocation.
fn admit_policy(
    source: &Work<'_>,
    action: &Action,
    verified: &VerifiedMainTokenActionAuth,
    config: &NodeMainTokenControllerBindingConfig,
) -> Result<(MemoryReservation, usize), WorkError> {
    let account = verified.account_id.len();
    let binding = account_or_bucket(action).len();
    let mut text = add(account, binding)?;
    let n = verified.signer_public_keys.len();
    let mut map_entries = 0usize;
    let mut key_entries = 0usize;
    // Only controller actions inspect the configuration. Count all possible
    // compared trusted keys instead of inventing a second policy lookup.
    if !matches!(
        action,
        Action::TransferMainToken { .. } | Action::ClaimMainTokenVesting { .. }
    ) {
        charge(source, 1, config.genesis_controller_account_id.len())?;
        text = add(text, config.genesis_controller_account_id.len())?;
        for (bucket, controller) in &config.treasury_bucket_controller_slots {
            let size = add(bucket.len(), controller.len())?;
            charge(source, 1, size)?;
            text = add(text, size)?;
            map_entries = add(map_entries, 1)?;
        }
        for (account_id, policy) in &config.controller_signer_policies {
            charge(source, 1, account_id.len())?;
            text = add(text, account_id.len())?;
            map_entries = add(map_entries, 1)?;
            for key in &policy.allowed_public_keys {
                charge(source, 1, key.len())?;
                key_entries = add(key_entries, 1)?;
            }
        }
    }
    // All normalized verified signer keys are bounded to the Ed25519 hex
    // width. The original policy's borrowed set and trusted allowlist need
    // no cloned signer strings. Overcount comparisons to cover BTree scans.
    for key in &verified.signer_public_keys {
        charge(source, 1, key.len())?;
        if key.len() != 64 {
            return Err(WorkError::Invalid("verified Main Token key width"));
        }
    }
    let map_work = mul(add(map_entries, 1)?, add(text, 1)?)?;
    let signer_work = mul(n, add(add(n, key_entries)?, 1)?)?;
    charge(
        source,
        add(map_entries, signer_work)?,
        add(map_work, mul(signer_work, 64)?)?,
    )?;
    let tree =
        oasis7_proto::memory_budget::requested_btree_bytes::<&str, ()>(n).ok_or_else(overflow)?;
    // All current policy errors have fixed labels, bounded integer fields,
    // and borrowed account/slot/key text. Include geometric format capacity.
    let refusal = add(mul(text, 8)?, 4096)?;
    let bytes = add(add(tree, refusal)?, std::mem::size_of::<PolicyRefusal>())?;
    charge(source, 1, bytes)?;
    Ok((source.reserve(bytes)?, refusal))
}

// Private owner qualification only. The pointer backing has its own fee;
// each boxed entry moves the already paid wrapper and its original children.
// No live queue or stateful admission uses this candidate yet.
struct PaidPendingOwnerV1 {
    entries: std::collections::VecDeque<Box<ReservedValue<crate::NodeConsensusAction>>>,
    capacity: usize,
    max_payload_bytes: usize,
    payload_bytes: usize,
    pool: MemoryBudget,
    _backing: MemoryReservation,
}

impl PaidPendingOwnerV1 {
    fn new(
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
    fn try_push(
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
    fn admit_bft(
        &mut self,
        candidate: &mut Option<ReservedValue<crate::NodeConsensusAction>>,
        work: &mut CanonicalCborWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<bool, WorkError> {
        use super::super::bft_action_validation::{QueueIdStatus, classify_queue_id};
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
        let status = classify_queue_id(self.entries.iter().map(|item| &***item), entry);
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
    fn retire_completed(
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

    fn pop(&mut self) -> Option<ReservedValue<crate::NodeConsensusAction>> {
        let entry = self.entries.pop_front()?;
        self.payload_bytes -= entry.payload_cbor.len();
        Some(*entry)
    }
}

impl NodeRuntime {
    /// The actual raw owner remains live during strict decoding and both
    /// verification phases. This private seam is a prerequisite to cutover,
    /// not a replacement for stateful profile admission or queue ownership.
    fn qualify_paid_main_token_v1(
        &self,
        raw: &ReservedValue<Vec<u8>>,
        work: &mut CanonicalCborWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<(), QualificationError> {
        let maximum = self.config.max_consensus_action_payload_bytes;
        let typed =
            decode_paid_native_catalog_v1(raw, &self.memory_budget, work, cancelled, maximum)
                .map_err(QualificationError::Decode)?;
        let envelope = typed.value();
        let ConsensusActionPayloadBody::RuntimeAction { action } = &envelope.body else {
            return Err(QualificationError::Work(WorkError::Invalid(
                "Main Token runtime body required",
            )));
        };
        let Some(ConsensusActionAuthEnvelope::MainTokenAction(proof)) = &envelope.auth else {
            return Err(QualificationError::Work(WorkError::Invalid(
                "Main Token proof required",
            )));
        };
        self.qualify_typed_main_token_v1(action, proof, work, cancelled)
    }

    /// Prepare a retained local wire record after strict proof qualification.
    /// The original remains paid until the destination has its own reservation.
    /// This is not queue acceptance: stateful admission and queue ownership
    /// transfer must still be performed by the actual producer/consumer.
    fn prepare_paid_main_token_original_v1(
        &self,
        action_id: u64,
        raw: &ReservedValue<Vec<u8>>,
        work: &mut CanonicalCborWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<ReservedValue<crate::NodeConsensusAction>, QualificationError> {
        let player = self.config.player_id.as_str();
        if action_id == 0
            || action_id == crate::REPLICATED_EXECUTION_INPUT_ACTION_ID
            || player.trim().is_empty()
            || player != player.trim()
            || player == crate::REPLICATED_EXECUTION_INPUT_SUBMITTER
        {
            return Err(QualificationError::Work(WorkError::Invalid(
                "local player action identity",
            )));
        }
        self.qualify_paid_main_token_v1(raw, work, cancelled)?;
        let source = Work {
            memory: &self.memory_budget,
            counters: RefCell::new(work),
            cancelled: RefCell::new(cancelled),
        };
        let admit = || -> Result<ReservedValue<crate::NodeConsensusAction>, WorkError> {
            // Charge the two linear byte traversals (copy and original hash)
            // before invoking the existing fixed identity constructor.
            for part in raw.as_slice().chunks(8192) {
                charge(&source, add(part.len(), 1)?, mul(part.len(), 2)?)?;
            }
            charge(&source, add(player.len(), 1)?, mul(player.len(), 4)?)?;
            let retained = add(
                std::mem::size_of::<ReservedValue<crate::NodeConsensusAction>>(),
                add(add(raw.len(), player.len())?, 64)?,
            )?;
            // The existing constructor consumes a String then builds its own
            // trimmed String. Its fixed hash output is part of retained.
            let _scratch = source.reserve(add(player.len(), 256)?)?;
            let fee = source.reserve(retained)?;
            let mut payload = Vec::new();
            payload
                .try_reserve_exact(raw.len())
                .map_err(|_| WorkError::ResourceLimited("Node original payload allocation"))?;
            if payload.capacity() != raw.len() {
                return Err(WorkError::ResourceLimited("Node original payload capacity"));
            }
            payload.extend_from_slice(raw.as_slice());
            let mut submitter = String::new();
            submitter
                .try_reserve_exact(player.len())
                .map_err(|_| WorkError::ResourceLimited("Node original player allocation"))?;
            if submitter.capacity() != player.len() {
                return Err(WorkError::ResourceLimited("Node original player capacity"));
            }
            submitter.push_str(player);
            let action = crate::NodeConsensusAction::from_payload(action_id, submitter, payload)
                .map_err(|_| WorkError::Invalid("Node original identity"))?;
            if action.payload_cbor.capacity() != raw.len()
                || action.submitter_player_id.capacity() != player.len()
                || action.payload_hash.capacity() != 64
            {
                return Err(WorkError::ResourceLimited(
                    "Node original retained capacity",
                ));
            }
            source.charge_work(0, 0)?;
            Ok(fee.retain(action))
        };
        admit().map_err(QualificationError::Work)
    }

    fn qualify_typed_main_token_v1(
        &self,
        action: &Action,
        proof: &MainTokenActionAuthProof,
        work: &mut CanonicalCborWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<(), QualificationError> {
        let source = Work {
            memory: &self.memory_budget,
            counters: RefCell::new(work),
            cancelled: RefCell::new(cancelled),
        };
        let verified = verify_main_token_runtime_action_auth_with_work_v1(
            action,
            proof,
            self.config.max_consensus_action_payload_bytes,
            &source,
        )
        .map_err(QualificationError::Proof)?;
        let config = &self.config.main_token_controller_binding;
        let (fee, maximum_refusal) = admit_policy(&source, action, verified.verified(), config)
            .map_err(QualificationError::Work)?;
        match validate_paid_controller_policy(action, proof, &verified, config) {
            Ok(()) => source.charge_work(0, 0).map_err(QualificationError::Work),
            Err(message) => {
                if message.capacity() > maximum_refusal {
                    return Err(QualificationError::Work(overflow()));
                }
                source
                    .charge_work(1, message.len() as u64)
                    .map_err(QualificationError::Work)?;
                Err(QualificationError::Policy(PolicyRefusal {
                    message,
                    _fee: fee,
                }))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NodeConfig, NodeRole};
    use ed25519_dalek::SigningKey;
    use oasis7_client_api::{
        consensus_action_wire::RuntimePayloadProjectionV1,
        runtime_action_auth::sign_main_token_runtime_action_auth,
    };
    use oasis7_wasm_abi::encode_canonical_cbor;

    fn allowance() -> CanonicalCborWorkV1 {
        CanonicalCborWorkV1 {
            visits_remaining: 100_000_000,
            bytes_remaining: 1 << 30,
            max_depth: 64,
            max_map_keys: 4096,
            max_key_bytes: 4096,
        }
    }

    fn fixture() -> (Vec<u8>, NodeConfig) {
        let private = "11".repeat(32);
        let public = hex::encode(
            SigningKey::from_bytes(&[0x11; 32])
                .verifying_key()
                .to_bytes(),
        );
        let action = Action::InitializeMainTokenGenesis {
            allocations: Vec::new(),
        };
        let proof =
            sign_main_token_runtime_action_auth(&action, "controller", &public, &private).unwrap();
        let envelope = RuntimePayloadProjectionV1::from_runtime_action_with_auth(
            action,
            ConsensusActionAuthEnvelope::MainTokenAction(proof),
        );
        let config = NodeConfig::new("node", "world", NodeRole::Observer)
            .unwrap()
            .with_main_token_controller_binding(
                NodeMainTokenControllerBindingConfig::default()
                    .with_genesis_controller_account_id("controller")
                    .unwrap()
                    .with_controller_signer_policy("controller", 1, vec![public])
                    .unwrap(),
            )
            .unwrap();
        (encode_canonical_cbor(&envelope).unwrap(), config)
    }

    fn raw(bytes: &[u8], pool: &MemoryBudget) -> ReservedValue<Vec<u8>> {
        let fee = pool.reserve(bytes.len(), MemoryClass::Ordinary).unwrap();
        let value = bytes.to_vec();
        assert_eq!(value.capacity(), bytes.len());
        fee.retain(value)
    }

    #[test]
    fn strict_proof_policy_qualification_uses_the_original_pool_and_refunds() {
        let (bytes, config) = fixture();
        let pool = MemoryBudget::new(16 << 20, 0).unwrap();
        let runtime = NodeRuntime::new_with_memory_budget(config.clone(), pool.clone());
        let original = raw(&bytes, &pool);
        let mut work = allowance();
        runtime
            .qualify_paid_main_token_v1(&original, &mut work, &mut || false)
            .unwrap();
        assert!(work.visits_remaining < allowance().visits_remaining);
        assert_eq!(pool.used(), original.reserved_bytes());
        let foreign = MemoryBudget::new(16 << 20, 0).unwrap();
        let other = raw(&bytes, &foreign);
        assert!(matches!(
            runtime.qualify_paid_main_token_v1(&other, &mut allowance(), &mut || false),
            Err(QualificationError::Decode(DecodeError::Memory))
        ));
        drop(other);
        assert_eq!(foreign.used(), 0);
        assert!(
            runtime
                .qualify_paid_main_token_v1(&original, &mut allowance(), &mut || true)
                .is_err()
        );
        assert_eq!(pool.used(), original.reserved_bytes());
        let mut wrong = config;
        wrong
            .main_token_controller_binding
            .genesis_controller_account_id = "other".into();
        let denied = NodeRuntime::new_with_memory_budget(wrong, pool.clone());
        let error = denied
            .qualify_paid_main_token_v1(&original, &mut allowance(), &mut || false)
            .unwrap_err();
        let QualificationError::Policy(refusal) = error else {
            panic!("expected policy refusal")
        };
        assert!(refusal.message.contains("genesis controller slot"));
        assert!(pool.used() > original.reserved_bytes());
        drop(refusal);
        assert_eq!(pool.used(), original.reserved_bytes());
        let mut low = bytes.len();
        let mut high = 16 << 20;
        while low < high {
            let n = low + (high - low) / 2;
            let candidate = MemoryBudget::new(n, 0).unwrap();
            let rt = NodeRuntime::new_with_memory_budget(runtime.config.clone(), candidate.clone());
            let input = raw(&bytes, &candidate);
            let result = rt.qualify_paid_main_token_v1(&input, &mut allowance(), &mut || false);
            let success = result.is_ok();
            drop(result);
            assert_eq!(candidate.used(), input.reserved_bytes());
            if success {
                high = n;
            } else {
                low = n + 1;
            }
        }
        assert!(low > bytes.len());
        for (limit, expected) in [(low - 1, false), (low, true)] {
            let candidate = MemoryBudget::new(limit, 0).unwrap();
            let rt = NodeRuntime::new_with_memory_budget(runtime.config.clone(), candidate.clone());
            let input = raw(&bytes, &candidate);
            let result = rt.qualify_paid_main_token_v1(&input, &mut allowance(), &mut || false);
            assert_eq!(result.is_ok(), expected);
            drop(result);
            assert_eq!(candidate.used(), input.reserved_bytes());
        }
        drop(original);
        assert_eq!(pool.used(), 0);
    }

    #[test]
    fn paid_pending_owner_preserves_originals_and_refunds_independently() {
        let (bytes, config) = fixture();
        let pool = MemoryBudget::new(16 << 20, 0).unwrap();
        let runtime = NodeRuntime::new_with_memory_budget(config.clone(), pool.clone());
        let input = raw(&bytes, &pool);
        let first = runtime
            .prepare_paid_main_token_original_v1(7, &input, &mut allowance(), &mut || false)
            .unwrap();
        let second = runtime
            .prepare_paid_main_token_original_v1(8, &input, &mut allowance(), &mut || false)
            .unwrap();
        let first_ptr = first.payload_cbor.as_ptr();
        let second_ptr = second.payload_cbor.as_ptr();
        let first_fee = first.reserved_bytes();
        let second_fee = second.reserved_bytes();
        drop(input);

        let backing = std::mem::size_of::<Box<ReservedValue<crate::NodeConsensusAction>>>();
        let short = MemoryBudget::new(backing - 1, 0).unwrap();
        assert!(PaidPendingOwnerV1::new(&short, 1, usize::MAX).is_err());
        assert_eq!(short.used(), 0);
        let exact = MemoryBudget::new(backing, 0).unwrap();
        let empty = PaidPendingOwnerV1::new(&exact, 1, usize::MAX).unwrap();
        assert_eq!(exact.used(), backing);
        drop(empty);
        assert_eq!(exact.used(), 0);

        let mut queue = PaidPendingOwnerV1::new(&pool, 1, usize::MAX).unwrap();
        assert!(queue.try_push(first).is_ok());
        let rejected = queue.try_push(second).unwrap_err();
        assert_eq!(rejected.payload_cbor.as_ptr(), second_ptr);
        assert_eq!(pool.used(), backing + first_fee + second_fee);
        let moved = queue.pop().unwrap();
        assert_eq!(moved.payload_cbor.as_ptr(), first_ptr);
        assert_eq!(moved.action_id, 7);
        assert!(queue.try_push(rejected).is_ok());
        drop(moved);
        assert_eq!(pool.used(), backing + second_fee);
        let foreign = MemoryBudget::new(16 << 20, 0).unwrap();
        let other_node = NodeRuntime::new_with_memory_budget(config, foreign.clone());
        let other_raw = raw(&bytes, &foreign);
        let other = other_node
            .prepare_paid_main_token_original_v1(9, &other_raw, &mut allowance(), &mut || false)
            .unwrap();
        drop(other_raw);
        let moved = queue.pop().unwrap();
        assert_eq!(moved.payload_cbor.as_ptr(), second_ptr);
        assert_eq!(moved.action_id, 8);
        let foreign_owner = queue.try_push(other).unwrap_err();
        assert_eq!(foreign_owner.action_id, 9);
        drop(foreign_owner);
        assert_eq!(foreign.used(), 0);
        assert!(queue.pop().is_none());
        drop(queue);
        assert_eq!(pool.used(), second_fee);
        drop(moved);
        assert_eq!(pool.used(), 0);
    }

    #[test]
    fn paid_bft_pending_admission_keeps_logical_bytes_and_original_owner() {
        let (bytes, config) = fixture();
        let pool = MemoryBudget::new(16 << 20, 0).unwrap();
        let runtime = NodeRuntime::new_with_memory_budget(config.clone(), pool.clone());
        let input = raw(&bytes, &pool);
        let make = |id| {
            runtime
                .prepare_paid_main_token_original_v1(id, &input, &mut allowance(), &mut || false)
                .unwrap()
        };
        let mut queue = PaidPendingOwnerV1::new(&pool, 2, bytes.len()).unwrap();
        let mut first = Some(make(7));
        let pointer = first.as_ref().unwrap().payload_cbor.as_ptr();
        assert!(
            queue
                .admit_bft(&mut first, &mut allowance(), &mut || false)
                .unwrap()
        );
        assert!(first.is_none());
        assert_eq!(queue.payload_bytes, bytes.len());

        let before = pool.used();
        let mut duplicate = Some(make(7));
        assert!(
            !queue
                .admit_bft(&mut duplicate, &mut allowance(), &mut || false)
                .unwrap()
        );
        assert!(duplicate.is_none());
        assert_eq!(pool.used(), before);
        assert_eq!(queue.payload_bytes, bytes.len());

        let mut other_config = config;
        other_config.player_id = "other-player".into();
        let other = NodeRuntime::new_with_memory_budget(other_config, pool.clone());
        let mut conflict = Some(
            other
                .prepare_paid_main_token_original_v1(7, &input, &mut allowance(), &mut || false)
                .unwrap(),
        );
        assert!(matches!(
            queue.admit_bft(&mut conflict, &mut allowance(), &mut || false),
            Err(WorkError::Invalid(_))
        ));
        assert!(conflict.is_some());
        drop(conflict);

        let mut second = Some(make(8));
        let second_ptr = second.as_ref().unwrap().payload_cbor.as_ptr();
        assert!(matches!(
            queue.admit_bft(&mut second, &mut allowance(), &mut || false),
            Err(WorkError::ResourceLimited(_))
        ));
        assert_eq!(second.as_ref().unwrap().payload_cbor.as_ptr(), second_ptr);
        assert!(matches!(
            queue.admit_bft(&mut second, &mut allowance(), &mut || true),
            Err(WorkError::Cancelled)
        ));
        assert_eq!(queue.payload_bytes, bytes.len());
        let moved = queue.pop().unwrap();
        assert_eq!(moved.payload_cbor.as_ptr(), pointer);
        assert_eq!(queue.payload_bytes, 0);
        assert!(
            queue
                .admit_bft(&mut second, &mut allowance(), &mut || false)
                .unwrap()
        );
        assert!(second.is_none());
        assert_eq!(queue.pop().unwrap().payload_cbor.as_ptr(), second_ptr);
        assert_eq!(queue.payload_bytes, 0);
        drop(moved);
        drop(queue);
        drop(input);
        assert_eq!(pool.used(), 0);
    }

    #[test]
    fn paid_pending_retirement_preserves_nonmatching_originals_and_refunds_exact_matches() {
        let (bytes, config) = fixture();
        let pool = MemoryBudget::new(16 << 20, 0).unwrap();
        let runtime = NodeRuntime::new_with_memory_budget(config, pool.clone());
        let input = raw(&bytes, &pool);
        let make = |id| {
            runtime
                .prepare_paid_main_token_original_v1(id, &input, &mut allowance(), &mut || false)
                .unwrap()
        };
        let first = make(7);
        let second = make(8);
        let first_fee = first.reserved_bytes();
        let second_ptr = second.payload_cbor.as_ptr();
        // Test-only independent completion records; not an authority proof.
        let completed = [
            (*first).clone(),
            crate::NodeConsensusAction::from_payload(8, "different-player", bytes.clone())
                .unwrap(),
        ];
        let mut queue = PaidPendingOwnerV1::new(&pool, 2, bytes.len() * 2).unwrap();
        assert!(queue.try_push(first).is_ok());
        assert!(queue.try_push(second).is_ok());
        let before = pool.used();

        let mut short = allowance();
        short.bytes_remaining = 0;
        assert!(matches!(
            queue.retire_completed(&completed, &mut short, &mut || false),
            Err(WorkError::ResourceLimited(_))
        ));
        assert!(matches!(
            queue.retire_completed(&completed, &mut allowance(), &mut || true),
            Err(WorkError::Cancelled)
        ));
        assert_eq!(queue.entries.len(), 2);
        assert_eq!(queue.payload_bytes, bytes.len() * 2);
        assert_eq!(pool.used(), before);

        queue
            .retire_completed(&completed, &mut allowance(), &mut || false)
            .unwrap();
        assert_eq!(queue.entries.len(), 1);
        assert_eq!(queue.payload_bytes, bytes.len());
        assert_eq!(pool.used(), before - first_fee);
        // A repeated completion is idempotent and cannot release the survivor.
        queue
            .retire_completed(&completed, &mut allowance(), &mut || false)
            .unwrap();
        assert_eq!(pool.used(), before - first_fee);
        let surviving = queue.pop().unwrap();
        assert_eq!(surviving.action_id, 8);
        assert_eq!(surviving.payload_cbor.as_ptr(), second_ptr);
        assert_eq!(queue.payload_bytes, 0);
        drop(surviving);
        drop(queue);
        drop(input);
        assert_eq!(pool.used(), 0);
    }

    #[test]
    fn prepared_original_keeps_both_owners_and_existing_wire_identity() {
        let (bytes, config) = fixture();
        let expected =
            crate::NodeConsensusAction::from_payload(7, config.player_id.clone(), bytes.clone())
                .unwrap();
        let pool = MemoryBudget::new(16 << 20, 0).unwrap();
        let runtime = NodeRuntime::new_with_memory_budget(config.clone(), pool.clone());
        let input = raw(&bytes, &pool);
        let mut calls = 0usize;
        let result = runtime
            .prepare_paid_main_token_original_v1(7, &input, &mut allowance(), &mut || {
                calls += 1;
                false
            })
            .unwrap();
        assert_eq!(&*result, &expected);
        assert!(result.uses_budget(&pool));
        assert_ne!(result.payload_cbor.as_ptr(), input.as_ptr());
        let retained = result.reserved_bytes();
        assert_eq!(pool.used(), input.reserved_bytes() + retained);
        drop(input);
        assert_eq!(pool.used(), retained);
        assert_eq!(&*result, &expected);
        drop(result);
        assert_eq!(pool.used(), 0);

        let input = raw(&bytes, &pool);
        let mut seen = 0usize;
        assert!(matches!(
            runtime.prepare_paid_main_token_original_v1(7, &input, &mut allowance(), &mut || {
                seen += 1;
                seen == calls
            },),
            Err(QualificationError::Work(WorkError::Cancelled))
        ));
        assert_eq!(pool.used(), input.reserved_bytes());
        assert!(
            runtime
                .prepare_paid_main_token_original_v1(0, &input, &mut allowance(), &mut || false,)
                .is_err()
        );
        let foreign = MemoryBudget::new(16 << 20, 0).unwrap();
        let other = raw(&bytes, &foreign);
        assert!(matches!(
            runtime
                .prepare_paid_main_token_original_v1(7, &other, &mut allowance(), &mut || false,),
            Err(QualificationError::Decode(DecodeError::Memory))
        ));
        drop(other);
        assert_eq!(foreign.used(), 0);
        drop(input);
        assert_eq!(pool.used(), 0);

        let mut low = bytes.len();
        let mut high = 16 << 20;
        while low < high {
            let limit = low + (high - low) / 2;
            let pool = MemoryBudget::new(limit, 0).unwrap();
            let node = NodeRuntime::new_with_memory_budget(config.clone(), pool.clone());
            let input = raw(&bytes, &pool);
            let result =
                node.prepare_paid_main_token_original_v1(7, &input, &mut allowance(), &mut || {
                    false
                });
            let success = result.is_ok();
            drop(result);
            assert_eq!(pool.used(), input.reserved_bytes());
            if success {
                high = limit;
            } else {
                low = limit + 1;
            }
        }
        assert!(low > bytes.len());
        for (limit, success) in [(low - 1, false), (low, true)] {
            let pool = MemoryBudget::new(limit, 0).unwrap();
            let node = NodeRuntime::new_with_memory_budget(config.clone(), pool.clone());
            let input = raw(&bytes, &pool);
            let result =
                node.prepare_paid_main_token_original_v1(7, &input, &mut allowance(), &mut || {
                    false
                });
            assert_eq!(result.is_ok(), success);
            drop(result);
            assert_eq!(pool.used(), input.reserved_bytes());
        }
    }
}
