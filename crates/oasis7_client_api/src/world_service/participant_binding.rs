//! Account-scoped observation only. No owner proof, private view or permission
//! to create a player can be recovered from this packet.
use crate::world_service::{
    SignedReadRequest, SignedServiceResponse, WorldIdentity,
    private_goal::verify_owner_signature_strict, request_digest,
};
use oasis7_agent_api::game::{DecimalU64, GameIdentityNamespaceV1};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Issuer-only first registration observation. Same request shape, separate
/// operation domain for both signatures and the request digest.
pub const PARTICIPANT_SLOT_PATH: &str = "/v1/world/participant-slot";
pub const PARTICIPANT_BINDING_PATH: &str = "/v1/world/participant-binding";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParticipantBindingRequestV1 {
    pub contract_version: u32,
    pub expected_world: WorldIdentity,
    pub trust_config_ref: String,
    pub observation_nonce: String,
    pub identity_namespace: GameIdentityNamespaceV1,
    pub account_id: String,
    pub branch_id: String,
    pub reorg_epoch: DecimalU64,
    pub policy_generation: DecimalU64,
    pub valid_from_tick: DecimalU64,
    pub valid_until_tick: DecimalU64,
}

fn valid_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 256 && s.trim() == s && !s.contains(char::is_control)
}
fn hex32(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl ParticipantBindingRequestV1 {
    pub fn validate(&self) -> Result<(), String> {
        self.expected_world.validate().map_err(|e| e.to_string())?;
        if self.contract_version != 1
            || !hex32(&self.observation_nonce)
            || !hex32(&self.trust_config_ref)
            || self.identity_namespace.instance_epoch.0 == 0
            || self.policy_generation.0 == 0
            || self
                .valid_until_tick
                .0
                .checked_sub(self.valid_from_tick.0)
                .is_none_or(|n| n > 16)
            || [
                &self.identity_namespace.service_id,
                &self.identity_namespace.environment_id,
                &self.account_id,
                &self.branch_id,
                &self.expected_world.world_id,
                &self.expected_world.genesis_digest,
            ]
            .iter()
            .any(|s| !valid_id(s))
        {
            return Err("invalid participant binding request".into());
        }
        Ok(())
    }
}

pub fn participant_owner_key_digest(owner_public_key: &str) -> Result<String, String> {
    if !hex32(owner_public_key) {
        return Err("invalid participant owner key".into());
    }
    request_digest("participant-owner-public-key-v1", &owner_public_key)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum ParticipantBindingStateV1 {
    /// No committed binding was observed. Registration may still be in flight.
    Unknown,
    Bound {
        agent_id: String,
        owner_key_digest: String,
        owner_generation: DecimalU64,
        control_generation: DecimalU64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum ParticipantSlotStateV1 {
    /// At this pin the complete registry was open, had capacity and had no
    /// committed binding for this account. This cannot exclude a pending
    /// submission, reserve a slot or authorize creation of an Owner.
    Vacant,
    Bound {
        agent_id: String,
        owner_key_digest: String,
        owner_generation: DecimalU64,
        control_generation: DecimalU64,
    },
}

pub type ParticipantBindingResponseV1 = ParticipantObservationV1<ParticipantBindingStateV1>;
pub type ParticipantSlotResponseV1 = ParticipantObservationV1<ParticipantSlotStateV1>;

// Only the two concrete response types are exported by participant_discovery.
// Their state fixes the signed domain, including for the shared Bound shape.
pub trait ObservationState: Serialize + serde::de::DeserializeOwned {
    const PATH: &'static str;
    fn validate_state(&self) -> Result<(), String>;
}

impl ObservationState for ParticipantBindingStateV1 {
    const PATH: &'static str = PARTICIPANT_BINDING_PATH;

    fn validate_state(&self) -> Result<(), String> {
        match self {
            Self::Unknown => Ok(()),
            Self::Bound {
                agent_id,
                owner_key_digest,
                owner_generation,
                control_generation,
            } => validate_bound(
                agent_id,
                owner_key_digest,
                *owner_generation,
                *control_generation,
            ),
        }
    }
}

impl ObservationState for ParticipantSlotStateV1 {
    const PATH: &'static str = PARTICIPANT_SLOT_PATH;

    fn validate_state(&self) -> Result<(), String> {
        match self {
            Self::Vacant => Ok(()),
            Self::Bound {
                agent_id,
                owner_key_digest,
                owner_generation,
                control_generation,
            } => validate_bound(
                agent_id,
                owner_key_digest,
                *owner_generation,
                *control_generation,
            ),
        }
    }
}

fn validate_bound(
    agent_id: &str,
    owner_key_digest: &str,
    owner_generation: DecimalU64,
    control_generation: DecimalU64,
) -> Result<(), String> {
    // #10349: populated control tables are not enabled in the current runtime.
    if !valid_id(agent_id)
        || !owner_key_digest.strip_prefix("blake3:").is_some_and(hex32)
        || owner_generation.0 == 0
        || control_generation.0 != 0
    {
        return Err("invalid participant binding observation".into());
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParticipantObservationV1<S> {
    pub schema_revision: u32,
    pub request_digest: String,
    pub observation_nonce: String,
    pub world: WorldIdentity,
    pub branch_id: String,
    pub reorg_epoch: DecimalU64,
    pub policy_generation: DecimalU64,
    pub logical_tick: DecimalU64,
    pub state: S,
}

impl<S: ObservationState> ParticipantObservationV1<S> {
    /// Construct the unsigned projection after the service has matched the
    /// entire request to a single pinned world.
    pub fn from_pin(
        request: &SignedReadRequest<ParticipantBindingRequestV1>,
        logical_tick: DecimalU64,
        state: S,
    ) -> Result<Self, String> {
        let q = &request.request;
        let view = Self {
            schema_revision: 1,
            request_digest: request_digest(S::PATH, request)?,
            observation_nonce: q.observation_nonce.clone(),
            world: q.expected_world.clone(),
            branch_id: q.branch_id.clone(),
            reorg_epoch: q.reorg_epoch,
            policy_generation: q.policy_generation,
            logical_tick,
            state,
        };
        view.validate(request)?;
        Ok(view)
    }

    /// Validate a typed projection only after verifying the original response.
    pub fn validate(
        &self,
        request: &SignedReadRequest<ParticipantBindingRequestV1>,
    ) -> Result<(), String> {
        let q = &request.request;
        q.validate()?;
        if self.schema_revision != 1
            || self.request_digest != request_digest(S::PATH, request)?
            || self.observation_nonce != q.observation_nonce
            || self.world != q.expected_world
            || self.branch_id != q.branch_id
            || self.reorg_epoch != q.reorg_epoch
            || self.policy_generation != q.policy_generation
            || !(q.valid_from_tick.0..=q.valid_until_tick.0).contains(&self.logical_tick.0)
        {
            return Err("participant binding observation context mismatch".into());
        }
        self.state.validate_state()
    }

    /// The authenticated issuer supplies its own fresh request and configured
    /// service pin. Verify the signed JSON value before narrowing the projection.
    pub fn verify(
        request: &SignedReadRequest<ParticipantBindingRequestV1>,
        response: &SignedServiceResponse<Value>,
        trusted_service_public_key: &str,
    ) -> Result<Self, String> {
        if request.request.trust_config_ref != trusted_service_public_key
            || response.request_digest != request_digest(S::PATH, request)?
        {
            return Err("participant binding response trust mismatch".into());
        }
        if S::PATH == PARTICIPANT_SLOT_PATH {
            verify_owner_signature_strict(
                S::PATH,
                &request.request,
                &request.subject_public_key,
                &request.signature_hex,
            )?;
        }
        verify_owner_signature_strict(
            S::PATH,
            &(&response.request_digest, &response.payload),
            trusted_service_public_key,
            &response.signature_hex,
        )?;
        let view: Self =
            serde_json::from_value(response.payload.clone()).map_err(|e| e.to_string())?;
        if serde_json::to_value(&view).map_err(|e| e.to_string())? != response.payload {
            return Err("unexpected participant binding response fields".into());
        }
        view.validate(request)?;
        Ok(view)
    }
}

#[cfg(test)]
#[path = "participant_binding_tests.rs"]
mod tests;
