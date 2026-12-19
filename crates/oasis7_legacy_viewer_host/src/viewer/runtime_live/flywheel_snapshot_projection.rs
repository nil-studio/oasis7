use super::agency_control::AgencyControlResponse;
use super::{ViewerResponse, ViewerRuntimeLiveServer, WorldSnapshot};
use oasis7_runtime::{
    StandingPolicyControlDispositionV1, StandingPolicyControlStageV1, StandingPolicyReplayMatchV1,
};
use oasis7_runtime_host::flywheel_projection::{
    HostAgentFlywheelFactsV1, collect_host_agent_flywheel_facts,
    infer_consumed_secondary_metrics_for_action,
};
use oasis7_world_projection::{dilemma_inbox::*, starter_cognitive_folding::*};
use oasis7_world_state::WorldState;
use oasis7_world_state::standing_policy::StandingPolicyAgencyControlRequestV1;
use std::collections::{VecDeque, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};
use std::sync::{Mutex, OnceLock};

type ProjectionCache = Mutex<VecDeque<(u64, PlayerFlywheelReadProjectionV1)>>;

fn projection_cache() -> &'static ProjectionCache {
    static CACHE: OnceLock<ProjectionCache> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(VecDeque::with_capacity(64)))
}

fn err(id: String, code: &str, msg: impl Into<String>) -> AgencyControlResponse {
    AgencyControlResponse::error(id, code, msg)
}

fn snapshot_fingerprint(s: &WorldSnapshot) -> Option<u64> {
    let pg = s.player_gameplay.as_ref()?;
    let mut h = DefaultHasher::new();
    (s.time, s.next_event_id, s.next_action_id, s.journal_len).hash(&mut h);
    if let Ok(b) = serde_json::to_vec(pg) {
        b.hash(&mut h);
    }
    if let Ok(b) = serde_json::to_vec(&s.runtime_snapshot) {
        b.hash(&mut h);
    }
    Some(h.finish())
}

pub(super) fn cache_snapshot_flywheel_projection(
    snapshot: &WorldSnapshot,
    projection: PlayerFlywheelReadProjectionV1,
) {
    if let (Some(fp), Ok(mut g)) = (snapshot_fingerprint(snapshot), projection_cache().lock()) {
        if g.len() >= 64 {
            g.pop_front();
        }
        g.push_back((fp, projection));
    }
}

pub(super) fn lookup_snapshot_flywheel_projection_for_response(
    response: &ViewerResponse,
) -> Option<PlayerFlywheelReadProjectionV1> {
    let (ViewerResponse::Snapshot { snapshot } | ViewerResponse::ScopeSnapshot { snapshot, .. }) =
        response
    else {
        return None;
    };
    let fp = snapshot_fingerprint(snapshot)?;
    projection_cache()
        .lock()
        .ok()?
        .iter()
        .rev()
        .find(|(k, _)| *k == fp)
        .map(|(_, v)| v.clone())
}

impl ViewerRuntimeLiveServer {
    pub(super) fn handle_standing_policy_control_request(
        &mut self,
        req: StandingPolicyAgencyControlRequestV1,
    ) -> AgencyControlResponse {
        let (id, ro) = (req.request_id.clone(), req.command.is_read_only());
        let fenced = self.resolve_authoritative_recovery_write_fence().is_err()
            || self.authoritative_recovery_write_fence.is_some();
        if self.chain_link_enabled() && !ro {
            return err(
                id,
                "canonical_agency_control_unavailable",
                "no canonical capability",
            );
        }
        if !ro && fenced {
            return err(
                id,
                "runtime_recovery_fenced",
                "controls fenced during recovery",
            );
        }
        if req.world_id != self.config.world_id || req.reorg_epoch != self.reorg_epoch {
            return err(
                id,
                "stale_world_position",
                "world or reorg epoch not current",
            );
        }
        let auth = self.current_owner_authority();
        match self
            .world
            .signed_standing_policy_control_replay(&req, &auth)
        {
            Ok(StandingPolicyReplayMatchV1::ExactReplay(r)) => {
                return AgencyControlResponse::success(
                    id,
                    serde_json::to_value(*r).unwrap_or_default(),
                );
            }
            Ok(StandingPolicyReplayMatchV1::IdentityConflict) => {
                return err(id, "policy_identity_conflict", "request_id conflict");
            }
            Ok(StandingPolicyReplayMatchV1::NoMatch) => {}
            Err(e) => return map_policy_error(id, e.stage, &format!("{:?}", e.source)),
        }
        drop(auth);
        let nonce = req.auth.as_ref().map_or(0, |p| p.nonce);
        if !ro
            && let Err(m) = self
                .llm_sidecar
                .validate_player_auth_nonce(&req.player_id, nonce)
        {
            return err(id, "auth_nonce_replay", m);
        }
        let mut next = self.world.clone();
        let out = match next
            .apply_signed_standing_policy_control(&req, &self.current_owner_authority())
        {
            Ok(r) => r,
            Err(e) => return map_policy_error(id, e.stage, &format!("{:?}", e.source)),
        };
        if !ro
            && let Err(m) = self
                .llm_sidecar
                .consume_player_auth_nonce(&req.player_id, nonce)
        {
            return err(id, "auth_nonce_replay", m);
        }
        if !self.chain_link_enabled()
            && !fenced
            && matches!(
                out.disposition,
                StandingPolicyControlDispositionV1::Applied
                    | StandingPolicyControlDispositionV1::ReadOnlyReconciled
            )
        {
            self.world = next;
        }
        AgencyControlResponse::success(id, serde_json::to_value(out).unwrap_or_default())
    }

    pub(super) fn build_snapshot_flywheel_projection(
        &self,
        runtime_state: &WorldState,
        player_id: Option<&str>,
        agent_id: Option<&str>,
        pg: &crate::simulator::PlayerGameplaySnapshot,
    ) -> PlayerFlywheelReadProjectionV1 {
        let f = if self.chain_link_enabled() {
            HostAgentFlywheelFactsV1::default()
        } else {
            collect_host_agent_flywheel_facts(&self.world, agent_id)
        };
        let receipts: Vec<DilemmaCommittedReceiptV1> =
            serde_json::from_value(serde_json::to_value(&f.committed_receipts).unwrap_or_default())
                .unwrap_or_default();
        let owner_ov = f.authoritative_live_owner_override();
        let act = pg.available_actions.first().map(|a| a.action_id.as_str());
        let consumes = infer_consumed_secondary_metrics_for_action(
            act,
            !f.delegation_authorizations.is_empty(),
        );
        let dilemma_inbox = build_dilemma_inbox_view(&DilemmaInboxProjectionInputV1 {
            state: runtime_state,
            retained_domain_events: &f.retained_domain_events,
            journal_evicted_count: f.journal_evicted_count,
            earliest_retained_event_seq_override: f.earliest_retained_event_seq,
            latest_known_event_seq_override: f.latest_retained_event_seq,
            authoritative_live_owner_id: owner_ov,
            caller_owner_id: player_id,
            controlled_agent_id: agent_id,
            last_acknowledged_seq: Some(0),
            standing_policies: &f.standing_policies,
            delegation_authorizations: &f.delegation_authorizations,
            committed_receipts: &receipts,
            receipt_refs: &f.receipt_refs,
        });
        let starter_cognitive_folding =
            build_starter_cognitive_folding_view(&StarterCognitiveFoldingInputV1 {
                state: runtime_state,
                authoritative_live_owner_id: owner_ov,
                caller_owner_id: player_id,
                controlled_agent_id: agent_id,
                is_starter_session: true,
                selected_candidate_consumes: &consumes,
                delegation_authorizations: &f.delegation_authorizations,
                standing_policies: &f.standing_policies,
                committed_receipts: &receipts,
                retained_domain_events: &f.retained_domain_events,
                requester_transit_job_ids: &[],
            });
        let own =
            player_id.is_some() && agent_id.is_some() && f.live_owner_id.as_deref() == player_id;
        let pi_id = pg
            .primary_intent
            .as_ref()
            .and_then(|pi| pi.intent_id.as_deref());
        let primary_intent_request_digest = if own {
            agent_id
                .and_then(|aid| runtime_state.agents.get(aid))
                .and_then(|a| a.intent.as_ref())
                .filter(|i| pi_id == Some(i.intent_id.as_str()))
                .map(|i| i.request_digest.clone())
        } else {
            None
        };
        let (standing_policies, standing_policy_events, delegation_authorizations) = if own {
            (
                f.standing_policies,
                f.standing_policy_events,
                f.delegation_authorizations,
            )
        } else {
            (Vec::new(), Vec::new(), Vec::new())
        };
        PlayerFlywheelReadProjectionV1 {
            standing_policies,
            standing_policy_events,
            delegation_authorizations,
            primary_intent_request_digest,
            dilemma_inbox,
            starter_cognitive_folding,
        }
    }
}

fn map_policy_error(
    id: String,
    stage: StandingPolicyControlStageV1,
    detail: &str,
) -> AgencyControlResponse {
    let code = match stage {
        StandingPolicyControlStageV1::Authentication => "auth_proof_invalid",
        StandingPolicyControlStageV1::Scope => "policy_scope_invalid",
        StandingPolicyControlStageV1::Identity => "policy_identity_conflict",
        StandingPolicyControlStageV1::NotFound => "policy_not_found",
        StandingPolicyControlStageV1::Revision => "policy_revision_stale",
        StandingPolicyControlStageV1::Apply => "policy_control_rejected",
    };
    err(id, code, detail)
}
