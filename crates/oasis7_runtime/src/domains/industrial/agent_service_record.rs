//! Runtime bridge seam for `AgentServiceRecordViewV1` and `owner_private` custom callsigns.
//!
//! Dark-staged (`#10618` PR 1/2): delegates pure badge derivation and ownership-generation
//! isolated callsign storage to `oasis7_world_state::agent_service_record`.

use super::{World, WorldError};

pub use oasis7_world_state::agent_service_record::{
    AGENT_SERVICE_RECORD_STATE_KEY, AgentServiceBadgeStateV1, AgentServiceRecordRegistryV1,
    AgentServiceRecordViewV1, DEFAULT_CLUTCH_ELECTRICITY_THRESHOLD, LiveAgentOwnershipV1,
    MAX_CUSTOM_CALLSIGN_SCALARS, PrivateCallsignRecordV1, ServiceBadgeReplayContextV1,
    ServiceBadgeV1, ServiceRecordAudienceV1, SettledServiceFactV1, callsign_storage_key,
    derive_service_badges_from_domain_events, record_settled_service_fact,
    sanitize_custom_callsign,
};

impl World {
    /// Set or clear an agent's `owner_private` custom callsign as its live owner.
    pub fn set_agent_custom_callsign(
        &mut self,
        agent_id: &str,
        caller_owner_id: &str,
        raw_callsign: &str,
    ) -> Result<Option<String>, WorldError> {
        self.state
            .set_agent_custom_callsign(agent_id, caller_owner_id, raw_callsign)
            .map_err(|err| WorldError::DistributedValidationFailed {
                reason: format!("{err:?}"),
            })
    }

    /// Record a settled service fact into the agent's deterministic badge state.
    pub fn record_agent_settled_service_fact(
        &mut self,
        fact: &SettledServiceFactV1,
    ) -> Result<AgentServiceBadgeStateV1, WorldError> {
        self.state
            .record_agent_settled_service_fact(fact)
            .map_err(|err| WorldError::DistributedValidationFailed {
                reason: format!("{err:?}"),
            })
    }

    /// Project an agent's service record view respecting `owner_private` callsign visibility.
    pub fn project_agent_service_record_for_audience(
        &self,
        agent_id: &str,
        canonical_label: &str,
        caller_owner_id: Option<&str>,
        caller_is_owner_private_audience: bool,
    ) -> AgentServiceRecordViewV1 {
        self.state.project_agent_service_record_for_audience(
            agent_id,
            canonical_label,
            caller_owner_id,
            caller_is_owner_private_audience,
        )
    }
}
