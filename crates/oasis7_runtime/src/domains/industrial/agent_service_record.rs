//! Runtime bridge seam for `AgentServiceRecordViewV1` and `owner_private` custom callsigns.
//!
//! Dark-staged (`#10618` PR 1/2): delegates pure badge derivation and ownership-generation
//! isolated callsign storage to `oasis7_world_state::agent_service_record`.

use super::{World, WorldError};
use crate::WorldEventBody;
use oasis7_wasm_abi::ModuleStateUpdate;

pub use oasis7_world_state::agent_service_record::{
    AGENT_SERVICE_RECORD_STATE_KEY, AgentServiceBadgeStateV1, AgentServiceRecordRegistryV1,
    AgentServiceRecordViewV1, DEFAULT_CLUTCH_ELECTRICITY_THRESHOLD, LiveAgentOwnershipV1,
    MAX_CUSTOM_CALLSIGN_SCALARS, PrivateCallsignRecordV1, ServiceBadgeReplayContextV1,
    ServiceBadgeV1, ServiceRecordAudienceV1, SettledServiceFactV1, callsign_storage_key,
    derive_service_badges_from_domain_events, record_settled_service_fact,
    sanitize_custom_callsign,
};

fn sr_err(err: impl std::fmt::Debug) -> WorldError {
    WorldError::DistributedValidationFailed {
        reason: format!("{err:?}"),
    }
}

impl World {
    fn commit_service_record(
        &mut self,
        staged: &oasis7_world_state::WorldState,
        trace_id: String,
    ) -> Result<(), WorldError> {
        let state = staged
            .agent_service_record_registry()
            .map_err(sr_err)?
            .encode_bytes();
        if self.state.module_states.get(AGENT_SERVICE_RECORD_STATE_KEY) == Some(&state) {
            return Ok(());
        }
        let u = ModuleStateUpdate {
            module_id: AGENT_SERVICE_RECORD_STATE_KEY.into(),
            trace_id,
            state,
        };
        self.append_event(WorldEventBody::ModuleStateUpdated(u), None)
            .map(|_| ())
    }

    /// Set or clear an agent's `owner_private` custom callsign as its live owner.
    pub fn set_agent_custom_callsign(
        &mut self,
        agent_id: &str,
        caller_owner_id: &str,
        raw_callsign: &str,
    ) -> Result<Option<String>, WorldError> {
        self.state
            .set_agent_custom_callsign(agent_id, caller_owner_id, raw_callsign)
            .map_err(sr_err)
    }

    /// Set or clear an agent's `owner_private` custom callsign via `ModuleStateUpdated`,
    /// supporting both `agent_claims` and Starter OC (`starter_oc_claims`) live owners.
    pub fn apply_owner_custom_callsign(
        &mut self,
        agent_id: &str,
        caller_owner_id: &str,
        raw_callsign: &str,
    ) -> Result<Option<String>, WorldError> {
        let mut s = self.state.clone();
        let out = if s.resolve_live_agent_ownership(agent_id).is_some() {
            s.set_agent_custom_callsign(agent_id, caller_owner_id, raw_callsign)
                .map_err(sr_err)?
        } else if s
            .starter_oc_claims
            .get(agent_id)
            .is_some_and(|c| c.player_id == caller_owner_id)
        {
            let sanitized = sanitize_custom_callsign(raw_callsign).map_err(sr_err)?;
            let mut reg = s.agent_service_record_registry().map_err(sr_err)?;
            let key = callsign_storage_key(agent_id, 0);
            match &sanitized {
                Some(cs) => {
                    reg.callsigns_by_generation.insert(
                        key,
                        PrivateCallsignRecordV1 {
                            agent_id: agent_id.into(),
                            owner_id: caller_owner_id.into(),
                            owner_generation: 0,
                            custom_callsign: cs.clone(),
                            updated_at_tick: s.time,
                        },
                    );
                }
                None => {
                    reg.callsigns_by_generation.remove(&key);
                }
            }
            s.store_agent_service_record_registry(&reg);
            sanitized
        } else {
            return Err(sr_err("caller is not live claim or starter owner"));
        };
        let tr = format!("service-record-callsign-{agent_id}-{}", self.state.time);
        self.commit_service_record(&s, tr)?;
        Ok(out)
    }

    /// Record a settled service fact into the agent's deterministic badge state.
    pub fn record_agent_settled_service_fact(
        &mut self,
        fact: &SettledServiceFactV1,
    ) -> Result<AgentServiceBadgeStateV1, WorldError> {
        self.state
            .record_agent_settled_service_fact(fact)
            .map_err(sr_err)
    }

    /// Record a settled service fact via a journaled `ModuleStateUpdated` event.
    pub fn record_agent_settled_service_fact_journaled(
        &mut self,
        fact: &SettledServiceFactV1,
    ) -> Result<AgentServiceBadgeStateV1, WorldError> {
        let mut s = self.state.clone();
        let out = s.record_agent_settled_service_fact(fact).map_err(sr_err)?;
        let tr = format!(
            "service-record-fact-{}-{}",
            fact.agent_id(),
            self.state.time
        );
        self.commit_service_record(&s, tr)?;
        Ok(out)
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
