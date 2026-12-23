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
    fn validate_state(
        &self,
        control: Option<&ParticipantControlReadV1>,
        tick: u64,
    ) -> Result<(), String>;
}

impl ObservationState for ParticipantBindingStateV1 {
    const PATH: &'static str = PARTICIPANT_BINDING_PATH;

    fn validate_state(
        &self,
        control: Option<&ParticipantControlReadV1>,
        tick: u64,
    ) -> Result<(), String> {
        match self {
            Self::Unknown if control.is_none() => Ok(()),
            Self::Unknown => Err("participant control without a binding".into()),
            Self::Bound {
                agent_id,
                owner_key_digest,
                owner_generation,
                control_generation,
            } => {
                validate_bound(agent_id, owner_key_digest, *owner_generation)?;
                match control {
                    None if control_generation.0 == 0 => Ok(()),
                    Some(c) if c.generation == *control_generation => c.validate(tick),
                    _ => Err("participant control observation mismatch".into()),
                }
            }
        }
    }
}

/// Account-scoped current facts only. A positive generation may have no
/// usable device (expired, exhausted or revoked). Never treat that as a
/// return to the initial Owner or as permission to allocate another one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParticipantControlReadV1 {
    pub account_key: String,
    pub binding_digest: String,
    pub policy_digest: String,
    pub generation: DecimalU64,
    pub current: Option<ProductionDeviceV1>,
    pub offer: Option<HandoverOfferV1>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoverOfferV1 {
    pub grant_id: String,
    pub task_id: String,
    pub remaining_batches: DecimalU64,
    pub valid_until_tick: DecimalU64,
    // Both absent for preauthorization; both present for single-device consent.
    pub device_fingerprint: Option<String>,
    pub handover_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProductionDeviceV1 {
    pub device_fingerprint: String,
    pub grant_id: String,
    pub task_id: String,
    pub remaining_batches: DecimalU64,
    pub valid_until_tick: DecimalU64,
}

impl ParticipantControlReadV1 {
    fn validate(&self, tick: u64) -> Result<(), String> {
        if [&self.binding_digest, &self.policy_digest, &self.account_key]
            .iter()
            .any(|s| !s.strip_prefix("blake3:").is_some_and(hex32))
        {
            return Err("invalid participant control scope".into());
        }
        if let Some(offer) = &self.offer {
            let target = match (&offer.device_fingerprint, &offer.handover_id) {
                (None, None) => true,
                (Some(key), Some(id)) => {
                    hex32(key)
                        && key.bytes().any(|b| b != b'0')
                        && valid_id(id)
                        && *id != offer.grant_id
                }
                _ => false,
            };
            if !target
                || !valid_id(&offer.grant_id)
                || !valid_id(&offer.task_id)
                || offer.remaining_batches.0 == 0
                || offer.valid_until_tick.0 < tick
            {
                return Err("invalid participant handover offer".into());
            }
        }
        if let Some(c) = &self.current
            && (self.generation.0 == 0
                || !hex32(&c.device_fingerprint)
                || c.device_fingerprint.bytes().all(|b| b == b'0')
                || !valid_id(&c.grant_id)
                || !valid_id(&c.task_id)
                || c.remaining_batches.0 == 0
                || c.valid_until_tick.0 < tick)
        {
            return Err("invalid current production device".into());
        }
        Ok(())
    }
}

impl ObservationState for ParticipantSlotStateV1 {
    const PATH: &'static str = PARTICIPANT_SLOT_PATH;

    fn validate_state(
        &self,
        control: Option<&ParticipantControlReadV1>,
        _: u64,
    ) -> Result<(), String> {
        if control.is_some() {
            return Err("participant slot cannot disclose device control".into());
        }
        match self {
            Self::Vacant => Ok(()),
            Self::Bound {
                agent_id,
                owner_key_digest,
                owner_generation,
                control_generation,
            } if control_generation.0 == 0 => {
                validate_bound(agent_id, owner_key_digest, *owner_generation)
            }
            Self::Bound { .. } => Err("initial issuance unavailable after handover".into()),
        }
    }
}

fn validate_bound(
    agent_id: &str,
    owner_key_digest: &str,
    owner_generation: DecimalU64,
) -> Result<(), String> {
    if !valid_id(agent_id)
        || !owner_key_digest.strip_prefix("blake3:").is_some_and(hex32)
        || owner_generation.0 == 0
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control: Option<ParticipantControlReadV1>,
}

impl<S: ObservationState> ParticipantObservationV1<S> {
    /// Construct the unsigned projection after the service has matched the
    /// entire request to a single pinned world.
    pub fn from_pin(
        request: &SignedReadRequest<ParticipantBindingRequestV1>,
        logical_tick: DecimalU64,
        state: S,
    ) -> Result<Self, String> {
        Self::from_pin_with_control(request, logical_tick, state, None)
    }

    pub fn from_pin_with_control(
        request: &SignedReadRequest<ParticipantBindingRequestV1>,
        logical_tick: DecimalU64,
        state: S,
        control: Option<ParticipantControlReadV1>,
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
            control,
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
        if let Some(control) = &self.control
            && control.account_key
                != request_digest(
                    "participant-account-world",
                    &(
                        &q.identity_namespace.service_id,
                        &q.identity_namespace.environment_id,
                        &q.account_id,
                        &q.expected_world.world_id,
                        &q.expected_world.genesis_digest,
                    ),
                )?
        {
            return Err("participant control account mismatch".into());
        }
        self.state
            .validate_state(self.control.as_ref(), self.logical_tick.0)
    }

    /// The authenticated issuer supplies its own fresh request and configured
    /// service pin. Verify the signed JSON value before narrowing the projection.
    pub fn verify(
        request: &SignedReadRequest<ParticipantBindingRequestV1>,
        response: &SignedServiceResponse<Value>,
        trusted_service_public_key: &str,
    ) -> Result<Self, String> {
        // The ordinary transport does not re-project against a second
        // qualified World. Only a formal binding can carry control facts.
        if response.payload.get("control").is_some()
            || request.request.trust_config_ref != trusted_service_public_key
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
