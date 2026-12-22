//! Formal participant observations accompany a public view. Its proof covers
//! that view, not the private registry. Consumers must reproject the account
//! against a matching qualified World before trusting the additional facts.
use super::{
    ParticipantBindingRequestV1, ParticipantBindingResponseV1, ParticipantPolicyRequestV1,
    ParticipantSlotResponseV1,
};
use crate::world_service::{
    ReadWorldViewRequest, ReadWorldViewResponse, SignedReadRequest, VIEW_PATH, WorldIdentity,
    private_goal::verify_owner_signature_strict, request_digest, sign_read_request,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const FORMAL_PARTICIPANT_PATH: &str = "/v1/world/formal-participant";
const POLICY: &str = "oasis7.formal-participant.policy.v1";
const BINDING: &str = "oasis7.formal-participant.binding.v1";
const SLOT: &str = "oasis7.formal-participant.slot.v1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FormalParticipantRequestV1 {
    pub read: SignedReadRequest<ReadWorldViewRequest>,
    pub query: FormalParticipantQueryV1,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "signed",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum FormalParticipantQueryV1 {
    Policy(SignedReadRequest<ParticipantPolicyRequestV1>),
    Binding(SignedReadRequest<ParticipantBindingRequestV1>),
    Slot(SignedReadRequest<ParticipantBindingRequestV1>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FormalParticipantResponseV1<T> {
    pub view: ReadWorldViewResponse<T>,
    pub observation: FormalParticipantObservationV1,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "result",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum FormalParticipantObservationV1 {
    Policy(Value),
    Binding(ParticipantBindingResponseV1),
    Slot(ParticipantSlotResponseV1),
}

// The public read carries a fresh nonce. The second signature binds its
// exact bytes (including anchor, reader, nonce and signature) to one purpose.
fn challenge(read: &SignedReadRequest<ReadWorldViewRequest>) -> Result<String, String> {
    request_digest(VIEW_PATH, read)?
        .strip_prefix("blake3:")
        .map(str::to_owned)
        .ok_or_else(|| "invalid formal participant challenge".into())
}

fn strict<T: Serialize>(domain: &str, input: &SignedReadRequest<T>) -> Result<(), String> {
    verify_owner_signature_strict(
        domain,
        &input.request,
        &input.subject_public_key,
        &input.signature_hex,
    )
}

impl FormalParticipantRequestV1 {
    /// Replaces the policy nonce with the digest of the signed read.
    pub fn policy(
        read: SignedReadRequest<ReadWorldViewRequest>,
        mut q: ParticipantPolicyRequestV1,
        key: &str,
    ) -> Result<Self, String> {
        q.observation_nonce = challenge(&read)?;
        Self::new(
            read,
            FormalParticipantQueryV1::Policy(sign_read_request(POLICY, q, key)?),
        )
    }

    /// Replaces the binding nonce with the digest of the signed read.
    pub fn binding(
        read: SignedReadRequest<ReadWorldViewRequest>,
        mut q: ParticipantBindingRequestV1,
        key: &str,
    ) -> Result<Self, String> {
        q.observation_nonce = challenge(&read)?;
        Self::new(
            read,
            FormalParticipantQueryV1::Binding(sign_read_request(BINDING, q, key)?),
        )
    }

    /// A slot observation cannot reserve a slot or authorize first issuance.
    pub fn slot(
        read: SignedReadRequest<ReadWorldViewRequest>,
        mut q: ParticipantBindingRequestV1,
        key: &str,
    ) -> Result<Self, String> {
        q.observation_nonce = challenge(&read)?;
        Self::new(
            read,
            FormalParticipantQueryV1::Slot(sign_read_request(SLOT, q, key)?),
        )
    }

    fn new(
        read: SignedReadRequest<ReadWorldViewRequest>,
        query: FormalParticipantQueryV1,
    ) -> Result<Self, String> {
        let request = Self { read, query };
        let pin = match &request.query {
            FormalParticipantQueryV1::Policy(s) => &s.request.trust_config_ref,
            FormalParticipantQueryV1::Binding(s) | FormalParticipantQueryV1::Slot(s) => {
                &s.request.trust_config_ref
            }
        };
        request.verify(&request.read.request.world, pin)?;
        Ok(request)
    }

    /// Verify both originals and configured pins. Only a current publication
    /// can establish issuer authority or qualify the caller's anchor.
    pub fn verify(&self, world: &WorldIdentity, service: &str) -> Result<(), String> {
        let r = &self.read.request;
        r.validate_formal_shape().map_err(|e| e.to_string())?;
        if r.scope_id != "public"
            || r.fixed_commit.is_some()
            || r.min_commit.is_some()
            || r.deadline_unix_ms.is_some()
            || &r.world != world
            || service.len() != 64
            || !service
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err("formal participant read requires the latest public view".into());
        }
        strict(VIEW_PATH, &self.read)?;
        let (expected, pin, reader, nonce) = match &self.query {
            FormalParticipantQueryV1::Policy(s) => {
                s.request.validate()?;
                strict(POLICY, s)?;
                (
                    &s.request.expected_world,
                    &s.request.trust_config_ref,
                    &s.subject_public_key,
                    &s.request.observation_nonce,
                )
            }
            FormalParticipantQueryV1::Binding(s) | FormalParticipantQueryV1::Slot(s) => {
                s.request.validate()?;
                let domain = if matches!(self.query, FormalParticipantQueryV1::Slot(_)) {
                    SLOT
                } else {
                    BINDING
                };
                strict(domain, s)?;
                (
                    &s.request.expected_world,
                    &s.request.trust_config_ref,
                    &s.subject_public_key,
                    &s.request.observation_nonce,
                )
            }
        };
        if expected != world
            || pin != service
            || reader != &self.read.subject_public_key
            || reader.eq_ignore_ascii_case(service)
            || nonce != &challenge(&self.read)?
        {
            return Err("formal participant read context mismatch".into());
        }
        Ok(())
    }
}

impl<T> FormalParticipantResponseV1<T> {
    /// Check correlation and response shape. Neither this check nor a service
    /// signature authenticates the attached account facts independently.
    pub fn validate_observation(&self, request: &FormalParticipantRequestV1) -> Result<(), String> {
        let read = &request.read.request;
        read.validate_formal_shape().map_err(|e| e.to_string())?;
        self.view.validate(read).map_err(|e| e.to_string())?;
        let proof = self
            .view
            .formal_proof
            .as_ref()
            .ok_or("missing participant view proof")?;
        proof.validate().map_err(|e| e.to_string())?;
        if self.view.formal_profile.as_ref() != Some(&proof.profile)
            || Some(&proof.anchor) != read.formal_anchor.as_ref()
            || self.view.execution_evidence_scope.is_some()
        {
            return Err("participant view does not match formal read".into());
        }
        let tick = self.view.logical_tick;
        let commit = &self.view.version.commit;
        let binding = &commit.binding;
        let (branch, reorg, observed) = match (&request.query, &self.observation) {
            (
                FormalParticipantQueryV1::Policy(s),
                FormalParticipantObservationV1::Policy(value),
            ) => {
                let p = &value["policy"];
                let reorg = binding.reorg_generation.to_string();
                let time = tick.to_string();
                if value["authority_source"] != "governed"
                    || value["world_id"] != commit.world.world_id
                    || value["genesis_digest"] != commit.world.genesis_digest
                    || value["branch_id"] != binding.branch_id
                    || value["reorg_epoch"] != reorg
                    || value["logical_tick"] != time
                    || p["world_id"] != commit.world.world_id
                    || p["genesis_digest"] != commit.world.genesis_digest
                    || p["issuer_public_key"] != s.subject_public_key
                    || p["api_rev"] != 1
                    || p["registry_complete"] != true
                    || !p["enabled"].is_boolean()
                    || value["available"] != p["enabled"]
                    || !matches!(p["max_grant_ticks"].as_u64(), Some(1..=256))
                    || p["max_participants"].as_u64().unwrap_or(0) == 0
                    || p["generation"].as_u64().unwrap_or(0) == 0
                {
                    return Err("formal participant policy mismatch".into());
                }
                return Ok(());
            }
            (FormalParticipantQueryV1::Binding(q), FormalParticipantObservationV1::Binding(v)) => {
                v.validate(q)?;
                (&v.branch_id, v.reorg_epoch.0, v.logical_tick.0)
            }
            (FormalParticipantQueryV1::Slot(q), FormalParticipantObservationV1::Slot(v)) => {
                v.validate(q)?;
                (&v.branch_id, v.reorg_epoch.0, v.logical_tick.0)
            }
            _ => return Err("formal participant response kind mismatch".into()),
        };
        if branch != &binding.branch_id || reorg != binding.reorg_generation || observed != tick {
            return Err("formal participant observation differs from the published view".into());
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "formal_participant_tests.rs"]
mod tests;
