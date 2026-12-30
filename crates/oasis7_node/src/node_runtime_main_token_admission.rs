//! Native qualification only: exact canonical raw owner, typed proof, and
//! Node controller policy under one continuing caller budget. No queue write,
//! consensus decision, execution admission or durable receipt is produced.
use crate::{NodeMainTokenControllerBindingConfig, NodeRuntime};
use oasis7_agent_api::world_action::Action;
use oasis7_client_api::{
    MainTokenActionAuthProof, VerifiedMainTokenActionAuth,
    consensus_action_wire::{
        ConsensusActionAuthEnvelope, ConsensusActionPayloadBody, decode_paid_native_catalog_v1,
    },
    runtime_action_auth::{
        PaidMainTokenAuthErrorV1, verify_main_token_runtime_action_auth_for_chain_with_work_v1,
    },
};
use oasis7_node_types::consensus_action_payload::validate_paid_controller_policy;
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
        Action::FundMainTokenTreasury {
            funder_account_id, ..
        } => funder_account_id,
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
        Action::TransferMainToken { .. }
            | Action::ClaimMainTokenVesting { .. }
            | Action::ClaimAgent { .. }
            | Action::ReleaseAgentClaim { .. }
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

#[path = "node_runtime_paid_original.rs"]
mod paid_original;
#[cfg(not(target_arch = "wasm32"))]
pub use paid_original::signed_agent::{SignedAgentRefusal, verify_signed_agent_fields_v1};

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
        let inline_proof;
        let proof = match &envelope.auth {
            Some(ConsensusActionAuthEnvelope::MainTokenAction(proof)) => proof,
            None if matches!(
                action,
                Action::ClaimAgent { .. } | Action::ReleaseAgentClaim { .. }
            ) =>
            {
                inline_proof =
                    oasis7_client_api::runtime_action_auth::extract_inline_agent_claim_auth_proof(
                        action,
                    )
                    .ok()
                    .flatten()
                    .ok_or(QualificationError::Work(WorkError::Invalid(
                        "Main Token proof required",
                    )))?;
                &inline_proof
            }
            _ => {
                return Err(QualificationError::Work(WorkError::Invalid(
                    "Main Token proof required",
                )));
            }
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
        let verified = verify_main_token_runtime_action_auth_for_chain_with_work_v1(
            action,
            proof,
            self.effective_chain_id(),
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
#[path = "node_runtime_main_token_admission_tests.rs"]
mod tests;
