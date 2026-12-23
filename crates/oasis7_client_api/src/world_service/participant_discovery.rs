//! Nonsecret, nonce-bound current participant policy discovery.
use super::WorldIdentity;
use super::{ReadWorldViewRequest, SignedReadRequest};
use oasis7_agent_api::game::{GameParticipantAdmissionV1, GameParticipantRegisterV1};
use serde::{Deserialize, Serialize};
pub const PARTICIPANT_POLICY_PATH: &str = "/v1/world/participant-policy";
pub const PARTICIPANT_OWNER_VIEW_PATH: &str = "/v1/world/participant-owner-view";
pub const PARTICIPANT_STARTER_ELIGIBILITY_PATH: &str = "/v1/world/participant-starter-eligibility";
#[path = "participant_binding.rs"]
mod binding;
pub use binding::{HandoverOfferV1, ParticipantControlReadV1, ProductionDeviceV1};
pub use binding::{
    PARTICIPANT_BINDING_PATH, PARTICIPANT_SLOT_PATH, ParticipantBindingRequestV1,
    ParticipantBindingResponseV1, ParticipantBindingStateV1, ParticipantSlotResponseV1,
    ParticipantSlotStateV1, participant_owner_key_digest,
};
#[path = "formal_participant.rs"]
mod formal_participant;
pub use formal_participant::{
    FORMAL_PARTICIPANT_PATH, FormalParticipantObservationV1, FormalParticipantQueryV1,
    FormalParticipantRequestV1, FormalParticipantResponseV1,
};
#[path = "formal_participant_issuer.rs"]
pub mod formal_issuer;
#[path = "formal_owner_authority.rs"]
pub mod formal_owner_authority;
#[path = "participant_policy_original.rs"]
mod policy_original;
pub use policy_original::ParticipantPolicyOriginalV1;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParticipantOwnerViewRequestV1 {
    pub owner: SignedReadRequest<GameParticipantRegisterV1>,
    pub admission: SignedReadRequest<GameParticipantAdmissionV1>,
    pub read: SignedReadRequest<ReadWorldViewRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_profile: Option<ParticipantOwnerViewProfileV1>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParticipantPolicyRequestV1 {
    pub contract_version: u32,
    pub expected_world: WorldIdentity,
    pub trust_config_ref: String,
    pub observation_nonce: String,
}
impl ParticipantPolicyRequestV1 {
    pub fn validate(&self) -> Result<(), String> {
        self.expected_world.validate().map_err(|e| e.to_string())?;
        if self.contract_version != 1
            || self.trust_config_ref.len() != 64
            || self.observation_nonce.len() != 64
            || !self
                .observation_nonce
                .bytes()
                .all(|v| v.is_ascii_hexdigit())
        {
            return Err("invalid participant policy request".into());
        }
        Ok(())
    }
}

/// Explicit bounded control observation; absent profile retains the legacy view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParticipantOwnerViewProfileV1 {
    OwnerControlV1,
    OwnerSetupV1,
    OwnerIndustryV1,
}

#[path = "owner_setup_observation.rs"]
mod owner_setup_observation;
pub use owner_setup_observation::OwnerSetupObservationV1;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParticipantOwnerControlViewV1 {
    pub canonical_agent_owner: oasis7_proto::viewer::CanonicalAgentOwnerFenceV1,
    pub game_task_control: Option<oasis7_agent_api::game::GameTaskControlV1>,
    // Absent in both legacy profiles; all three extensions are required by
    // OwnerIndustryV1. Some(empty) authenticates an empty complete grant list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_delegation_source_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_delegation_authorizations:
        Option<Vec<oasis7_agent_api::world_quote::AgentDelegationAuthorizationV1>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ordinary_starter: Option<oasis7_agent_api::world_action::OrdinaryStarterStatusV1>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParticipantOwnerControlResponseV1 {
    pub schema_revision: u32,
    pub world: WorldIdentity,
    pub version: super::ProjectionVersion,
    pub logical_tick: u64,
    pub view: ParticipantOwnerControlViewV1,
}
impl ParticipantOwnerControlResponseV1 {
    pub fn validate(&self, request: &ParticipantOwnerViewRequestV1) -> Result<(), String> {
        if request.read.request.formal_anchor.is_some() {
            return Err("ordinary owner observation cannot use a formal anchor".into());
        }
        self.validate_control(request)
    }

    /// Validate the bounded observation against an independently pinned current
    /// publication. The caller must also authenticate the service signature over
    /// the complete original request and response. This is not a history proof.
    pub fn validate_formal(
        &self,
        request: &ParticipantOwnerViewRequestV1,
        expected: &super::FormalReadAnchorRefV1,
    ) -> Result<(), String> {
        let read = &request.read.request;
        read.validate_formal_shape().map_err(|e| e.to_string())?;
        let commit = &self.version.commit;
        let owner = &request.owner.request;
        let grant = &request.admission.request;
        // validate_control binds each supported profile to its exact projection.
        if read.formal_anchor.as_ref() != Some(expected)
            || read.min_commit.is_some()
            || commit.position != expected.position
            || commit.execution_block_hash != expected.record_id
            || commit.binding.provider_world_id != self.world.world_id
            || owner.world_id != self.world.world_id
            || owner.genesis_digest != self.world.genesis_digest
            || owner.owner_public_key != request.read.subject_public_key
            || grant.world_id != owner.world_id
            || grant.genesis_digest != owner.genesis_digest
            || grant.owner_public_key != owner.owner_public_key
            || grant.account_id != owner.account_id
            || !grant
                .identity_namespace
                .same_authority(&owner.identity_namespace)
            || grant.branch_id != commit.binding.branch_id
            || grant.reorg_epoch.0 != commit.binding.reorg_generation
            || grant.valid_from_tick.0 > self.logical_tick
            || grant.valid_until_tick.0 < self.logical_tick
        {
            return Err("formal participant owner publication mismatch".into());
        }
        self.validate_control(request)
    }

    fn validate_control(&self, request: &ParticipantOwnerViewRequestV1) -> Result<(), String> {
        use super::authority::request_digest;
        match request.response_profile {
            Some(ParticipantOwnerViewProfileV1::OwnerControlV1)
                if self.view.native_delegation_source_id.is_none()
                    && self.view.native_delegation_authorizations.is_none()
                    && self.view.ordinary_starter.is_none() => {}
            Some(ParticipantOwnerViewProfileV1::OwnerIndustryV1)
                if self.view.native_delegation_source_id.is_some()
                    && self.view.native_delegation_authorizations.is_some()
                    && self.view.ordinary_starter.is_some() => {}
            _ => return Err("invalid participant owner observation profile".into()),
        }
        request.read.request.validate().map_err(|e| e.to_string())?;
        self.version.commit.validate().map_err(|e| e.to_string())?;
        let owner = &self.view.canonical_agent_owner;
        let binding = &self.version.commit.binding;
        if self.schema_revision != 1
            || self.world != request.read.request.world
            || self.version.commit.world != self.world
            || self.version.visibility_scope != request.read.request.scope_id
            || self.version.visibility_scope != format!("agent:{}", owner.agent_id)
            || request.read.request.fixed_commit.is_some()
            || request.read.request.observation_nonce.is_none()
            || self.version.projection_revision != request_digest("projection", &self.view)?
            || owner.world_id != self.world.world_id
            || owner.public_key != request.read.subject_public_key
            || owner.public_key != request.owner.subject_public_key
            || owner.canonical_authority.branch_id != binding.branch_id
            || owner.reorg_epoch != binding.reorg_generation
        {
            return Err("invalid participant owner control observation".into());
        }
        if self
            .view
            .native_delegation_source_id
            .as_ref()
            .is_some_and(|source| source.trim().is_empty())
            || self
                .view
                .native_delegation_authorizations
                .as_deref()
                .unwrap_or_default()
                .iter()
                .any(|authorization| {
                    authorization.grant.agent_id != owner.agent_id
                        || authorization.grant.resource_kind != "electricity"
                        || authorization.cost_units != 0
                        || authorization
                            .spent_units
                            .checked_add(authorization.remaining_units)
                            != Some(authorization.grant.limit_units)
                })
        {
            return Err("invalid participant native delegation observation".into());
        }
        if let Some(starter) = &self.view.ordinary_starter {
            validate_starter_owner_observation(starter, owner)?;
        }
        if let Some(minimum) = &request.read.request.min_commit
            && !self
                .version
                .commit
                .satisfies_minimum(minimum)
                .map_err(|e| e.to_string())?
        {
            return Err("participant owner control read not caught up".into());
        }
        if self.view.game_task_control.as_ref().is_some_and(|task| {
            task.schema_revision != 1
                || task.agent_id != owner.agent_id
                || task.world_id != self.world.world_id
                || task.genesis_digest != self.world.genesis_digest
                || task.owner_public_key != owner.public_key
                || task.owner_binding != owner.player_id
                || task.owner_generation.0 != owner.canonical_authority.agent_identity_generation
                || task.branch_id != binding.branch_id
                || task.reorg_epoch.0 != binding.reorg_generation
        }) {
            return Err("participant task differs from owner control observation".into());
        }
        Ok(())
    }
}

fn validate_starter_owner_observation(
    status: &oasis7_agent_api::world_action::OrdinaryStarterStatusV1,
    owner: &oasis7_proto::viewer::CanonicalAgentOwnerFenceV1,
) -> Result<(), String> {
    if status
        .owner_binding
        .as_ref()
        .is_some_and(|binding| binding != &owner.player_id)
        || status.owner_generation.is_some_and(|generation| {
            generation != owner.canonical_authority.agent_identity_generation
        })
        || status.owner_binding.is_some() != status.owner_generation.is_some()
        || (status.eligible && (status.owner_binding.is_none() || status.claim.is_some()))
        || status.offers.iter().any(|(key, row)| {
            key != &row.offer.offer_id
                || status.world_binding.as_ref() != Some(&row.offer.world_binding)
        })
        || status.claim.as_ref().is_some_and(|claim| {
            claim.agent_id != owner.agent_id
                || claim.owner_binding != owner.player_id
                || status.world_binding.as_ref() != Some(&claim.world_binding)
                || claim.receipt.actor_id != claim.agent_id
                || claim.first_production.as_ref().is_some_and(|first| {
                    first.agent_id != claim.agent_id
                        || first.owner_binding != claim.owner_binding
                        || first.site_id != claim.site_id
                        || first.factory_id != claim.factory_id
                        || first.profile_id != claim.profile_id
                        || first.profile_revision != claim.profile_revision
                        || first.recipe_id != claim.recipe_id
                })
        })
    {
        return Err("participant starter differs from current owner observation".into());
    }
    Ok(())
}

#[cfg(test)]
#[path = "participant_owner_control_tests.rs"]
mod owner_control_tests;
