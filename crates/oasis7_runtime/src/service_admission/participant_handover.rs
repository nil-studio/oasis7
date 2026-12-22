//! dark: #10349. Deterministic proof validation on a single frozen World.
//!
//! Simulation cannot install a controller. Publication verifies every proof
//! again at the actual commit boundary. Its exclusive writer remains
//! unavailable in production until all affected actions are fenced.
use super::participant::{ParticipantEntryPolicyV1, namespace_was_authorized};
use super::participant_policy::policy_digest;
use crate::World;
use oasis7_agent_api::game::GameParticipantReceiptV1;
use oasis7_client_api::world_service::{
    private_goal::verify_owner_signature_strict, signing_bytes,
};
use oasis7_world_state::service_admission::participant_control::{
    ControlChangeV1, ControlOutcomeV1, ControlRequestV1, ParticipantControlV1, binding_digest,
    proof::{
        ControlIntentV1, ControlProofV1, DEVICE_ACCEPT, FRESH_ADMISSION, OWNER_GRANT, OWNER_REVOKE,
        device_fingerprint,
    },
};
use std::borrow::Cow;

pub mod production;
pub mod transaction;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preview {
    Proposed(ControlOutcomeV1),
    /// A previous outcome in this projection. Never renews a lease, grants
    /// access to the historical receipt or authorizes another operation.
    Replayed(ControlOutcomeV1),
}

/// Project successive operations without modifying the World. Only the
/// selected participant's history is copied, at most once on a new operation.
pub struct ControlSimulation<'a> {
    policy: &'a ParticipantEntryPolicyV1,
    receipt: &'a GameParticipantReceiptV1,
    account_key: String,
    policy_digest: String,
    binding_digest: String,
    branch: String,
    reorg_epoch: u64,
    tick: u64,
    row: Option<Cow<'a, ParticipantControlV1>>,
}

impl<'a> ControlSimulation<'a> {
    /// The key is a lookup selector only. No external row, issuer, clock or
    /// branch may be supplied in place of the current World's authority.
    pub fn new(world: &'a World, key: &str) -> Result<Self, String> {
        let state = world.capability_revocation_state();
        let registry = &state.participants;
        let policy = registry
            .policy
            .as_ref()
            .ok_or("participant policy unavailable")?;
        let receipt = registry
            .bindings
            .get(key)
            .ok_or("participant registration unavailable")?;
        let runtime = world
            .current_cognition_runtime_binding()
            .map_err(|e| format!("{e:?}"))?;
        let manifest = world.chain_resource_manifest();
        let tick = world.state().time;
        if policy.api_rev != 1
            || !policy.registry_complete
            || policy.generation == 0
            || !(1..=256).contains(&policy.max_grant_ticks)
            || policy.world_id != manifest.world_id
            || policy.world_id != runtime.world_id
            || manifest.genesis_ref.as_ref() != Some(&policy.genesis_digest)
            || receipt.api_rev != 1
            || receipt.world_id != policy.world_id
            || receipt.genesis_digest != policy.genesis_digest
            || receipt.registered_tick.0 > tick
            || !receipt
                .identity_namespace
                .same_authority(&policy.identity_namespace)
            || receipt.identity_namespace.instance_epoch.0
                > policy.identity_namespace.instance_epoch.0
            || !namespace_was_authorized(world, &receipt.identity_namespace)
        {
            return Err("participant control authority mismatch".into());
        }
        validate_owner(world, receipt, policy)?;
        let row = state.participant_controls.get(key);
        if let Some(existing) = row {
            existing.validate_binding(receipt, policy, tick)?;
        }
        Ok(Self {
            policy,
            receipt,
            account_key: key.to_owned(),
            policy_digest: policy_digest(policy)?,
            binding_digest: binding_digest(receipt)?,
            branch: runtime.branch_id,
            reorg_epoch: runtime.reorg_epoch,
            tick,
            row: row.map(Cow::Borrowed),
        })
    }

    /// Compare a proposed manual batch against the pinned participant and
    /// the latest device grant. The public key must come from the separately
    /// verified command. Success is only a projection, never permission to
    /// publish, debit quota, bypass a task fence or skip quote verification.
    pub fn projected_production_spend(
        &self,
        agent: &str,
        generation: u64,
        device_public_key: &[u8; 32],
        grant_id: &str,
        task_id: &str,
        batches: u64,
    ) -> Result<u64, String> {
        if agent != self.receipt.agent_id {
            return Err("participant control Agent mismatch".into());
        }
        self.row
            .as_ref()
            .ok_or("participant control unavailable")?
            .projected_production_spend(
                generation,
                device_fingerprint(device_public_key),
                grant_id,
                task_id,
                batches,
                self.tick,
            )
    }

    fn check_scope(&self, intent: &ControlIntentV1) -> Result<(), String> {
        if intent.account_key != self.account_key
            || intent.binding_digest != self.binding_digest
            || intent.policy_digest != self.policy_digest
            || intent.branch_id != self.branch
            || intent.reorg_epoch != self.reorg_epoch
        {
            return Err("participant control scope mismatch".into());
        }
        Ok(())
    }

    fn check_window(&self, intent: &ControlIntentV1) -> Result<(), String> {
        if intent.valid_from_tick > self.tick
            || intent.valid_until_tick < self.tick
            || intent
                .valid_until_tick
                .checked_sub(intent.valid_from_tick)
                .is_none_or(|n| n > self.policy.max_grant_ticks)
        {
            return Err("participant control proof outside validity".into());
        }
        Ok(())
    }

    pub fn apply(&mut self, proof: &ControlProofV1) -> Result<Preview, String> {
        let intent = &proof.signer.request;
        self.check_scope(intent)?;
        authenticate(proof, self.receipt, self.policy)?;
        // Each action has exactly one signer role and an authenticated key
        // determined by the intent and pinned authority. Digest canonical
        // semantics, not the spelling of signature hex or supplied evidence.
        let request = ControlRequestV1 {
            operation_id: intent.operation_id.clone(),
            expected_generation: intent.expected_generation,
            change: intent.change.clone(),
            evidence_digest: *blake3::hash(&signing_bytes(
                "participant_control_verified_intent_v1",
                intent,
            )?)
            .as_bytes(),
        };
        if let Some(existing) = &self.row
            && let Some(original) = existing.recorded(&request)?
        {
            return Ok(Preview::Replayed(original));
        }
        self.check_window(intent)?;
        // Like validate_registration, policy.enabled gates new participants.
        // A confirmed existing binding still needs the current policy digest
        // and fresh issuer proof for each handover, even during closure.
        let outcome = match &mut self.row {
            Some(row) => row.to_mut().record(request, self.tick)?,
            None => {
                let next = ParticipantControlV1::start(
                    self.receipt,
                    self.policy,
                    request.clone(),
                    self.tick,
                )?;
                let original = next
                    .recorded(&request)?
                    .ok_or("missing participant control outcome")?;
                self.row = Some(Cow::Owned(next));
                original
            }
        };
        Ok(Preview::Proposed(outcome))
    }

    #[cfg(test)]
    pub(crate) fn into_candidate(self) -> Option<ParticipantControlV1> {
        self.row.map(Cow::into_owned)
    }
}

fn public_key(text: &str) -> Result<[u8; 32], String> {
    let mut bytes = [0; 32];
    hex::decode_to_slice(text, &mut bytes).map_err(|e| e.to_string())?;
    Ok(bytes)
}

fn validate_owner(
    world: &World,
    receipt: &GameParticipantReceiptV1,
    policy: &ParticipantEntryPolicyV1,
) -> Result<(), String> {
    let identity = world
        .current_agent_identity(&receipt.agent_id)
        .ok_or("participant identity unavailable")?;
    let owner = world
        .current_participant_owner(world.capability_revocation_state(), receipt)
        .ok_or("participant canonical owner unavailable")?;
    if !world.state().agents.contains_key(&receipt.agent_id)
        || identity.owner_binding != receipt.owner_binding
        || identity.generation != receipt.owner_generation.0
        || owner.player_id != receipt.owner_binding
        || owner.generation != receipt.owner_generation.0
        || owner.public_key.as_ref() != Some(&receipt.owner_public_key)
        || public_key(&receipt.owner_public_key)? == public_key(&policy.issuer_public_key)?
    {
        return Err("participant control owner mismatch".into());
    }
    Ok(())
}

fn authenticate(
    proof: &ControlProofV1,
    receipt: &GameParticipantReceiptV1,
    policy: &ParticipantEntryPolicyV1,
) -> Result<(), String> {
    let signed = &proof.signer;
    let intent = &signed.request;
    let domain = match &intent.change {
        ControlChangeV1::Consume { .. } => {
            return Err("production requires an authorized task".into());
        }
        ControlChangeV1::Grant(_) | ControlChangeV1::Revoke { .. } => {
            if proof.fresh_issuer_signature.is_some()
                || signed.subject_public_key != receipt.owner_public_key
            {
                return Err("participant control requires the original owner".into());
            }
            if matches!(intent.change, ControlChangeV1::Grant(_)) {
                OWNER_GRANT
            } else {
                OWNER_REVOKE
            }
        }
        ControlChangeV1::Handover { device, .. } => {
            let key = public_key(&signed.subject_public_key)?;
            if key == public_key(&policy.issuer_public_key)?
                || key == public_key(&receipt.owner_public_key)?
                || device_fingerprint(&key) != *device
            {
                return Err("participant control target mismatch".into());
            }
            let signature = proof
                .fresh_issuer_signature
                .as_deref()
                .ok_or("fresh participant admission required")?;
            verify_owner_signature_strict(
                FRESH_ADMISSION,
                intent,
                &policy.issuer_public_key,
                signature,
            )?;
            DEVICE_ACCEPT
        }
    };
    verify_owner_signature_strict(
        domain,
        intent,
        &signed.subject_public_key,
        &signed.signature_hex,
    )
}
