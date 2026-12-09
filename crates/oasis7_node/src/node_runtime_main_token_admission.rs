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
}
