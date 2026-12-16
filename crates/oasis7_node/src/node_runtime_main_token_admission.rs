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
use std::cell::RefCell;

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

// The stream mirrors each step and emitted byte through charge_work and
// additionally bills the allocator for key comparisons and index copies.
// Keep its local limits separate so callbacks can debit the continuing meter.
struct StreamLoan<'a, 'w> {
    source: &'a Work<'w>,
    limits: CanonicalCborWorkV1,
}

impl std::ops::Deref for StreamLoan<'_, '_> {
    type Target = CanonicalCborWorkV1;
    fn deref(&self) -> &Self::Target {
        &self.limits
    }
}

impl std::ops::DerefMut for StreamLoan<'_, '_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.limits
    }
}

impl Drop for StreamLoan<'_, '_> {
    fn drop(&mut self) {
        // Never refund allocator-only charges or double-bill mirrored work.
        let mut remaining = self.source.counters.borrow_mut();
        remaining.visits_remaining = remaining.visits_remaining.min(self.limits.visits_remaining);
        remaining.bytes_remaining = remaining.bytes_remaining.min(self.limits.bytes_remaining);
    }
}

impl<'w> CapabilityCanonicalWorkV1 for Work<'w> {
    type Loan<'a>
        = StreamLoan<'a, 'w>
    where
        Self: 'a;

    fn is_metered(&self) -> bool {
        true
    }

    fn loan_canonical_work(&self) -> Self::Loan<'_> {
        let current = self.counters.borrow();
        StreamLoan {
            source: self,
            limits: CanonicalCborWorkV1 {
                visits_remaining: current.visits_remaining,
                bytes_remaining: current.bytes_remaining,
                max_depth: current.max_depth,
                max_map_keys: current.max_map_keys,
                max_key_bytes: current.max_key_bytes,
            },
        }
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

#[path = "node_runtime_cleanup_qualification.rs"]
mod cleanup_qualification;

// Dark #8337: keep the existing candidate separate from proof qualification.
#[path = "node_runtime_paid_pending_owner.rs"]
mod paid_pending_owner;
#[cfg(test)]
use paid_pending_owner::PaidPendingOwnerV1;

impl NodeRuntime {
    /// Exercise the actual proof and policy checks without queue admission.
    #[cfg(feature = "test-hooks")]
    pub fn check_paid_main_token_for_test(
        &self,
        raw: &ReservedValue<Vec<u8>>,
        work: &mut CanonicalCborWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<(), &'static str> {
        self.qualify_paid_main_token_v1(raw, work, cancelled)
            .map_err(|error| match error {
                QualificationError::Decode(_) => "decode",
                QualificationError::Work(_) => "work",
                QualificationError::Proof(_) => "proof",
                QualificationError::Policy(_) => "policy",
            })
    }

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
            // The prevalidated, exact-size submitter moves into the action.
            // Its only allocation and the hash output are already in retained.
            let _scratch = source.reserve(256)?;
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
    fn direct_scheduler_decodes_but_cannot_qualify_as_main_token() {
        use oasis7_client_api::{
            action_seed::ActionSeedDecode, consensus_action_wire::NativeCatalogEnvelopeV1,
            legacy_world_service::WorldServicePayloadV1, world_service::SubmitIntentRequest,
        };
        let mut request = SubmitIntentRequest::<WorldServicePayloadV1>::minimal_seed_fixture();
        request.signed_payload =
            WorldServicePayloadV1::Scheduler(ActionSeedDecode::minimal_seed_fixture());
        let envelope = NativeCatalogEnvelopeV1 {
            version: 1,
            gameplay_submission_origin: None,
            auth: None,
            body: ConsensusActionPayloadBody::WorldServiceIntent { request },
        };
        let bytes = encode_canonical_cbor(&envelope).unwrap();
        let pool = MemoryBudget::new(16 << 20, 0).unwrap();
        let runtime = NodeRuntime::new_with_memory_budget(fixture().1, pool.clone());
        let original = raw(&bytes, &pool);
        let mut work = allowance();
        assert!(matches!(
            runtime.qualify_paid_main_token_v1(&original, &mut work, &mut || false),
            Err(QualificationError::Work(WorkError::Invalid(
                "Main Token runtime body required"
            )))
        ));
        assert!(work.bytes_remaining < allowance().bytes_remaining);
        assert_eq!(pool.used(), original.reserved_bytes());

        // Exhaust the same decode one byte before the body classification.
        let mut short = allowance();
        short.bytes_remaining -= work.bytes_remaining + 1;
        assert!(matches!(
            runtime.qualify_paid_main_token_v1(&original, &mut short, &mut || false),
            Err(QualificationError::Decode(DecodeError::Work))
        ));
        assert_eq!(pool.used(), original.reserved_bytes());
        assert!(matches!(
            runtime.qualify_paid_main_token_v1(&original, &mut allowance(), &mut || true),
            Err(QualificationError::Decode(DecodeError::Cancelled))
        ));
        assert_eq!(pool.used(), original.reserved_bytes());
        assert_eq!(original.as_slice(), bytes.as_slice());
        drop(original);
        assert_eq!(pool.used(), 0);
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
        assert_eq!(queue.payload_bytes(), bytes.len());

        let before = pool.used();
        let mut duplicate = Some(make(7));
        assert!(
            !queue
                .admit_bft(&mut duplicate, &mut allowance(), &mut || false)
                .unwrap()
        );
        assert!(duplicate.is_none());
        assert_eq!(pool.used(), before);
        assert_eq!(queue.payload_bytes(), bytes.len());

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
        assert_eq!(queue.payload_bytes(), bytes.len());
        let moved = queue.pop().unwrap();
        assert_eq!(moved.payload_cbor.as_ptr(), pointer);
        assert_eq!(queue.payload_bytes(), 0);
        assert!(
            queue
                .admit_bft(&mut second, &mut allowance(), &mut || false)
                .unwrap()
        );
        assert!(second.is_none());
        assert_eq!(queue.pop().unwrap().payload_cbor.as_ptr(), second_ptr);
        assert_eq!(queue.payload_bytes(), 0);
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
            crate::NodeConsensusAction::from_payload(8, "different-player", bytes.clone()).unwrap(),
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
        assert_eq!(queue.len(), 2);
        assert_eq!(queue.payload_bytes(), bytes.len() * 2);
        assert_eq!(pool.used(), before);

        queue
            .retire_completed(&completed, &mut allowance(), &mut || false)
            .unwrap();
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.payload_bytes(), bytes.len());
        assert_eq!(pool.used(), before - first_fee);
        // A repeated completion is idempotent and cannot release the survivor.
        queue
            .retire_completed(&completed, &mut allowance(), &mut || false)
            .unwrap();
        assert_eq!(pool.used(), before - first_fee);
        let surviving = queue.pop().unwrap();
        assert_eq!(surviving.action_id, 8);
        assert_eq!(surviving.payload_cbor.as_ptr(), second_ptr);
        assert_eq!(queue.payload_bytes(), 0);
        drop(surviving);
        drop(queue);
        drop(input);
        assert_eq!(pool.used(), 0);
    }

    #[test]
    fn paid_pending_borrowed_originals_and_short_owner_refusal() {
        let (bytes, config) = fixture();
        let pool = MemoryBudget::new(16 << 20, 0).unwrap();
        let runtime = NodeRuntime::new_with_memory_budget(config.clone(), pool.clone());
        let input = raw(&bytes, &pool);
        let first = runtime
            .prepare_paid_main_token_original_v1(7, &input, &mut allowance(), &mut || false)
            .unwrap();
        let pointer = first.payload_cbor.as_ptr();
        let mut queue = PaidPendingOwnerV1::new(&pool, 2, bytes.len() * 2).unwrap();
        assert!(queue.try_push(first).is_ok());
        let exact =
            crate::NodeConsensusAction::from_payload(8, config.player_id.clone(), bytes.clone())
                .unwrap();
        let required = std::mem::size_of::<ReservedValue<crate::NodeConsensusAction>>()
            + exact.payload_cbor.capacity()
            + exact.submitter_player_id.capacity()
            + exact.payload_hash.capacity();
        // Deliberately underpaid test fixture; not a production constructor.
        let short = pool
            .reserve(required - 1, MemoryClass::Ordinary)
            .unwrap()
            .retain(exact);
        let before = pool.used();
        let short = queue.try_push(short).unwrap_err();
        assert_eq!(pool.used(), before);
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.payload_bytes(), bytes.len());
        let mut borrowed = queue.originals();
        assert_eq!(borrowed.len(), 1);
        assert_eq!(borrowed.clone().next().unwrap().action_id, 7);
        assert_eq!(
            borrowed.clone().next().unwrap().payload_cbor.as_ptr(),
            pointer
        );
        assert_eq!(borrowed.next().unwrap().payload_cbor.as_ptr(), pointer);
        drop(borrowed);
        drop(short);
        drop(queue);
        drop(input);
        assert_eq!(pool.used(), 0);
    }

    #[test]
    fn paid_pending_distinct_ids_charge_probes_without_payload_comparison() {
        let (bytes, config) = fixture();
        let pool = MemoryBudget::new(16 << 20, 0).unwrap();
        let runtime = NodeRuntime::new_with_memory_budget(config, pool.clone());
        let input = raw(&bytes, &pool);
        let make = |id| {
            runtime
                .prepare_paid_main_token_original_v1(id, &input, &mut allowance(), &mut || false)
                .unwrap()
        };
        let mut queue = PaidPendingOwnerV1::new(&pool, 2, bytes.len() * 2).unwrap();
        assert!(queue.try_push(make(7)).is_ok());
        let mut second = Some(make(8));
        let mut work = allowance();
        work.bytes_remaining = 0;
        assert!(
            queue
                .admit_bft(&mut second, &mut work, &mut || false)
                .unwrap()
        );
        assert_eq!(work.bytes_remaining, 0);
        assert_eq!(queue.len(), 2);

        let different = make(9);
        let before = pool.used();
        queue
            .retire_completed(std::slice::from_ref(&*different), &mut work, &mut || false)
            .unwrap();
        assert_eq!(queue.len(), 2);
        assert_eq!(pool.used(), before);
        let same = make(7);
        assert!(matches!(
            queue.retire_completed(std::slice::from_ref(&*same), &mut work, &mut || false),
            Err(WorkError::ResourceLimited(_))
        ));
        assert_eq!(queue.len(), 2);
        drop(same);
        drop(different);
        drop(queue);
        drop(input);
        assert_eq!(pool.used(), 0);
    }

    #[test]
    fn paid_pending_default_window_admits_originals_and_refunds_at_capacity() {
        let config = NodeConfig::new("node", "world", NodeRole::Observer).unwrap();
        let count = config.max_pending_consensus_actions;
        let logical_limit = config.max_pending_consensus_action_queue_bytes;
        let payload_len = logical_limit / count;
        assert_eq!(count, 4096);
        assert_eq!(logical_limit, 64 << 20);
        assert_eq!(payload_len * count, logical_limit);
        let pool = config.consensus_memory_budget();
        let mut queue = PaidPendingOwnerV1::new(&pool, count, logical_limit).unwrap();
        let make = |id: u64| {
            // Storage/layout qualification only, not an authorization fixture.
            // Charge the retained wrapper/children before allocating them.
            let player = "reader";
            let bytes = std::mem::size_of::<ReservedValue<crate::NodeConsensusAction>>()
                + payload_len
                + player.len()
                + 64;
            let _scratch = pool
                .reserve(256 + player.len(), MemoryClass::Ordinary)
                .unwrap();
            let fee = pool.reserve(bytes, MemoryClass::Ordinary).unwrap();
            let action =
                crate::NodeConsensusAction::from_payload(id, player, vec![0; payload_len]).unwrap();
            assert_eq!(action.payload_cbor.capacity(), payload_len);
            assert_eq!(action.submitter_player_id.capacity(), player.len());
            assert_eq!(action.payload_hash.capacity(), 64);
            fee.retain(action)
        };
        for id in 1..=count as u64 {
            assert!(queue.try_push(make(id)).is_ok());
        }
        assert_eq!(queue.len(), count);
        assert_eq!(queue.payload_bytes(), logical_limit);
        let full = pool.used();
        assert!(full > logical_limit);
        let first = queue.originals().next().unwrap().payload_cbor.as_ptr();

        // Exercise the live V3 prefix counter and paid copier on the actual
        // retained iterator, without staging a second uncharged action list.
        let selected =
            crate::node_bft_v3_runtime::assert_retained_window_selection(queue.originals(), &pool);
        let proposal_fee = selected.reserved_bytes();
        assert_eq!(pool.used(), full + proposal_fee);
        drop(selected);
        assert_eq!(
            queue.originals().next().unwrap().payload_cbor.as_ptr(),
            first
        );
        assert_eq!(pool.used(), full);

        let mut duplicate = Some(make(1));
        assert!(
            !queue
                .admit_bft(&mut duplicate, &mut allowance(), &mut || false)
                .unwrap()
        );
        assert!(duplicate.is_none());
        assert_eq!(pool.used(), full);

        let mut distinct = Some(make(count as u64 + 1));
        let candidate_pointer = distinct.as_ref().unwrap().payload_cbor.as_ptr();
        let mut work = allowance();
        work.bytes_remaining = 0;
        assert!(matches!(
            queue.admit_bft(&mut distinct, &mut work, &mut || false),
            Err(WorkError::ResourceLimited(_))
        ));
        assert_eq!(
            distinct.as_ref().unwrap().payload_cbor.as_ptr(),
            candidate_pointer
        );
        assert_eq!(queue.len(), count);
        assert_eq!(queue.payload_bytes(), logical_limit);
        assert_eq!(
            queue.originals().next().unwrap().payload_cbor.as_ptr(),
            first
        );
        drop(distinct);
        assert_eq!(pool.used(), full);

        let original = queue.pop().unwrap();
        assert_eq!(original.payload_cbor.as_ptr(), first);
        assert_eq!(queue.payload_bytes(), logical_limit - payload_len);
        assert_eq!(pool.used(), full);
        let original_fee = original.reserved_bytes();
        drop(original);
        assert_eq!(pool.used(), full - original_fee);

        // Feed the actual paid V3 prefix to the retirement predicate. This
        // simulates completion only and does not confer consensus authority.
        let selected =
            crate::node_bft_v3_runtime::assert_retained_window_selection(queue.originals(), &pool);
        let survivor = queue.originals().nth(2).unwrap().payload_cbor.as_ptr();
        let before = pool.used();
        let mut short = allowance();
        short.bytes_remaining = 0;
        assert!(matches!(
            queue.retire_completed(selected.as_slice(), &mut short, &mut || false),
            Err(WorkError::ResourceLimited(_))
        ));
        assert_eq!(pool.used(), before);
        assert_eq!(queue.len(), count - 1);
        queue
            .retire_completed(selected.as_slice(), &mut allowance(), &mut || false)
            .unwrap();
        assert_eq!(queue.len(), count - 3);
        assert_eq!(queue.payload_bytes(), logical_limit - 3 * payload_len);
        assert_eq!(
            queue.originals().next().unwrap().payload_cbor.as_ptr(),
            survivor
        );
        assert_eq!(pool.used(), before - 2 * original_fee);
        drop(queue);
        assert_eq!(pool.used(), selected.reserved_bytes());
        assert_eq!((selected[0].action_id, selected[1].action_id), (2, 3));
        drop(selected);
        assert_eq!(pool.used(), 0);
    }

    #[test]
    fn paid_reserved_input_replacement_preserves_both_owners() {
        use crate::{
            NodeReplicatedExecutionInputV1, REPLICATED_EXECUTION_INPUT_ACTION_ID,
            REPLICATED_EXECUTION_INPUT_SUBMITTER,
        };

        let pool = MemoryBudget::new(1 << 20, 0).unwrap();
        let make = |height, budget: &MemoryBudget| {
            // Independent test fixture, not the production paid binder.
            let input = NodeReplicatedExecutionInputV1::new("test", height, vec![1, 2, 3]);
            let action = crate::NodeConsensusAction::from_payload(
                REPLICATED_EXECUTION_INPUT_ACTION_ID,
                REPLICATED_EXECUTION_INPUT_SUBMITTER,
                input.encode().unwrap(),
            )
            .unwrap();
            let bytes = std::mem::size_of::<ReservedValue<crate::NodeConsensusAction>>()
                + action.payload_cbor.capacity()
                + action.payload_hash.capacity()
                + action.submitter_player_id.capacity();
            budget
                .reserve(bytes, MemoryClass::Ordinary)
                .unwrap()
                .retain(action)
        };
        let original = make(0, &pool);
        let mut replacement = Some(make(1, &pool));
        let original_pointer = original.payload_cbor.as_ptr();
        let replacement_pointer = replacement.as_ref().unwrap().payload_cbor.as_ptr();
        let original_bytes = original.payload_cbor.len();
        let replacement_bytes = replacement.as_ref().unwrap().payload_cbor.len();
        let original_fee = original.reserved_bytes();
        let mut queue =
            PaidPendingOwnerV1::new(&pool, 1, original_bytes.max(replacement_bytes)).unwrap();
        assert!(queue.try_push(original).is_ok());
        let before = pool.used();

        let foreign = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut foreign_input = Some(make(1, &foreign));
        assert!(matches!(
            queue.replace_reserved_input(&mut foreign_input, &mut allowance(), &mut || false),
            Err(WorkError::Invalid(_))
        ));
        assert!(foreign_input.is_some());
        drop(foreign_input);
        assert_eq!(foreign.used(), 0);

        assert!(matches!(
            queue.replace_reserved_input(&mut replacement, &mut allowance(), &mut || true),
            Err(WorkError::Cancelled)
        ));
        assert_eq!(queue.payload_bytes(), original_bytes);
        assert_eq!(
            queue.originals().next().unwrap().payload_cbor.as_ptr(),
            original_pointer
        );
        assert_eq!(
            replacement.as_ref().unwrap().payload_cbor.as_ptr(),
            replacement_pointer
        );
        assert_eq!(pool.used(), before);

        let old = queue
            .replace_reserved_input(&mut replacement, &mut allowance(), &mut || false)
            .unwrap();
        assert!(replacement.is_none());
        assert_eq!(old.payload_cbor.as_ptr(), original_pointer);
        assert_eq!(queue.payload_bytes(), replacement_bytes);
        assert_eq!(
            queue.originals().next().unwrap().payload_cbor.as_ptr(),
            replacement_pointer
        );
        assert_eq!(pool.used(), before);
        drop(old);
        assert_eq!(pool.used(), before - original_fee);

        let mut larger = Some(make(256, &pool));
        assert!(larger.as_ref().unwrap().payload_cbor.len() > replacement_bytes);
        let before = pool.used();
        assert!(matches!(
            queue.replace_reserved_input(&mut larger, &mut allowance(), &mut || false),
            Err(WorkError::ResourceLimited(_))
        ));
        assert!(larger.is_some());
        assert_eq!(queue.payload_bytes(), replacement_bytes);
        assert_eq!(pool.used(), before);
        drop(larger);
        drop(queue);
        assert_eq!(pool.used(), 0);
    }

    #[test]
    fn prepared_original_reserves_one_submitter_and_refunds_fixed_scratch() {
        let (bytes, mut config) = fixture();
        // Make final ownership exceed the transient proof-validation peak.
        config.player_id = "p".repeat(1 << 20);
        let retained = std::mem::size_of::<ReservedValue<crate::NodeConsensusAction>>()
            + bytes.len()
            + config.player_id.len()
            + 64;
        let pool = MemoryBudget::new(bytes.len() + retained + 256, 0).unwrap();
        let runtime = NodeRuntime::new_with_memory_budget(config, pool.clone());
        let input = raw(&bytes, &pool);
        let blocker = pool.reserve(1, MemoryClass::Ordinary).unwrap();
        assert!(matches!(
            runtime.prepare_paid_main_token_original_v1(7, &input, &mut allowance(), &mut || false),
            Err(QualificationError::Work(WorkError::ResourceLimited(
                "Node Main Token memory"
            )))
        ));
        assert_eq!(pool.used(), input.reserved_bytes() + 1);
        drop(blocker);
        let action = runtime
            .prepare_paid_main_token_original_v1(7, &input, &mut allowance(), &mut || false)
            .unwrap();
        assert_eq!(action.reserved_bytes(), retained);
        assert_eq!(action.submitter_player_id, runtime.config.player_id);
        assert_eq!(pool.used(), input.reserved_bytes() + retained);
        drop(action);
        assert_eq!(pool.used(), input.reserved_bytes());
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
