use super::agency_control::AgencyControlResponse;
use super::{ViewerResponse, ViewerRuntimeLiveServer, WorldSnapshot};
use oasis7_runtime::{
    StandingPolicyControlDispositionV1, StandingPolicyControlStageV1, StandingPolicyReplayMatchV1,
};
use oasis7_runtime_host::flywheel_projection::{
    HostAgentFlywheelFactsV1, collect_host_agent_flywheel_facts,
    infer_consumed_secondary_metrics_for_action,
};
use oasis7_world_projection::dilemma_inbox::{
    DilemmaCommittedReceiptV1, DilemmaInboxProjectionInputV1, build_dilemma_inbox_view,
};
use oasis7_world_projection::starter_cognitive_folding::{
    PlayerFlywheelReadProjectionV1, StarterCognitiveFoldingInputV1,
    build_starter_cognitive_folding_view,
};
use oasis7_world_state::WorldState;
use oasis7_world_state::standing_policy::StandingPolicyAgencyControlRequestV1;
use std::collections::VecDeque;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::{Mutex, OnceLock};

const MAX_CACHED_SNAPSHOT_PROJECTIONS: usize = 64;
type ProjectionCache = Mutex<VecDeque<(u64, PlayerFlywheelReadProjectionV1)>>;

fn projection_cache() -> &'static ProjectionCache {
    static CACHE: OnceLock<ProjectionCache> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(VecDeque::with_capacity(MAX_CACHED_SNAPSHOT_PROJECTIONS)))
}

fn snapshot_fingerprint(snapshot: &WorldSnapshot) -> Option<u64> {
    let pg = snapshot.player_gameplay.as_ref()?;
    let mut hasher = DefaultHasher::new();
    snapshot.time.hash(&mut hasher);
    snapshot.next_event_id.hash(&mut hasher);
    snapshot.next_action_id.hash(&mut hasher);
    snapshot.journal_len.hash(&mut hasher);
    pg.controlled_agent_id.hash(&mut hasher);
    pg.player_session_bound.hash(&mut hasher);
    pg.status_line.hash(&mut hasher);
    if let Ok(bytes) = serde_json::to_vec(&snapshot.runtime_snapshot) {
        bytes.hash(&mut hasher);
    }
    Some(hasher.finish())
}

pub(super) fn lookup_snapshot_flywheel_projection_for_response(
    response: &ViewerResponse,
) -> Option<PlayerFlywheelReadProjectionV1> {
    let snapshot = match response {
        ViewerResponse::Snapshot { snapshot } | ViewerResponse::ScopeSnapshot { snapshot, .. } => {
            snapshot
        }
        _ => return None,
    };
    let fp = snapshot_fingerprint(snapshot)?;
    let guard = projection_cache().lock().ok()?;
    guard
        .iter()
        .rev()
        .find(|(k, _)| *k == fp)
        .map(|(_, v)| v.clone())
}

impl ViewerRuntimeLiveServer {
    pub(super) fn handle_standing_policy_control_request(
        &mut self,
        request: StandingPolicyAgencyControlRequestV1,
    ) -> AgencyControlResponse {
        let req_id = request.request_id.clone();
        if self.chain_link_enabled() && !request.command.is_read_only() {
            return AgencyControlResponse::error(
                req_id,
                "canonical_agency_control_unavailable",
                "world service has no registered canonical standing-policy capability",
            );
        }
        if !request.command.is_read_only()
            && (self.resolve_authoritative_recovery_write_fence().is_err()
                || self.authoritative_recovery_write_fence.is_some())
        {
            return AgencyControlResponse::error(
                req_id,
                "runtime_recovery_fenced",
                "standing-policy controls are unavailable while Runtime recovery is unresolved",
            );
        }
        if request.world_id != self.config.world_id || request.reorg_epoch != self.reorg_epoch {
            return AgencyControlResponse::error(
                req_id,
                "stale_world_position",
                "request world or reorg epoch is no longer current",
            );
        }
        match self
            .world
            .signed_standing_policy_control_replay(&request, &self.current_owner_authority())
        {
            Ok(StandingPolicyReplayMatchV1::ExactReplay(res)) => {
                return AgencyControlResponse::success(
                    req_id,
                    serde_json::to_value(*res).unwrap_or_default(),
                );
            }
            Ok(StandingPolicyReplayMatchV1::IdentityConflict) => {
                return AgencyControlResponse::error(
                    req_id,
                    "policy_identity_conflict",
                    "request_id already exists with a different standing-policy command",
                );
            }
            Ok(StandingPolicyReplayMatchV1::NoMatch) => {}
            Err(err) => return map_policy_error(req_id, err.stage, &format!("{:?}", err.source)),
        }
        let nonce = request.auth.as_ref().map_or(0, |proof| proof.nonce);
        if !request.command.is_read_only()
            && let Err(msg) = self
                .llm_sidecar
                .validate_player_auth_nonce(&request.player_id, nonce)
        {
            return AgencyControlResponse::error(req_id, "auth_nonce_replay", msg);
        }
        let mut candidate = self.world.clone();
        let outcome = match candidate
            .apply_signed_standing_policy_control(&request, &self.current_owner_authority())
        {
            Ok(res) => res,
            Err(err) => return map_policy_error(req_id, err.stage, &format!("{:?}", err.source)),
        };
        if !request.command.is_read_only()
            && let Err(msg) = self
                .llm_sidecar
                .consume_player_auth_nonce(&request.player_id, nonce)
        {
            return AgencyControlResponse::error(req_id, "auth_nonce_replay", msg);
        }
        if outcome.disposition == StandingPolicyControlDispositionV1::Applied {
            self.world = candidate;
        }
        AgencyControlResponse::success(req_id, serde_json::to_value(outcome).unwrap_or_default())
    }

    pub(super) fn record_snapshot_flywheel_projection(
        &self,
        runtime_state: &WorldState,
        snapshot_player_id: Option<&str>,
        snapshot_bound_agent_id: Option<&str>,
        snapshot: &WorldSnapshot,
    ) {
        let Some(fp) = snapshot_fingerprint(snapshot) else {
            return;
        };
        let facts = if self.chain_link_enabled() {
            HostAgentFlywheelFactsV1::default()
        } else {
            collect_host_agent_flywheel_facts(&self.world, snapshot_bound_agent_id)
        };
        let committed_receipts: Vec<DilemmaCommittedReceiptV1> = facts
            .committed_receipts
            .iter()
            .map(|r| DilemmaCommittedReceiptV1 {
                receipt_id: r.receipt_id.clone(),
                applied: r.applied,
                policy_id: r.policy_id.clone(),
                intent_id: r.intent_id.clone(),
                grant_id: r.grant_id.clone(),
                target_object_id: r.target_object_id.clone(),
                action_id: r.action_id,
                cost_units: r.cost_units,
                domain_event_refs: r.domain_event_refs.clone(),
                owner_control_refs: r.owner_control_refs.clone(),
            })
            .collect();
        let owner_override = facts.authoritative_live_owner_override();
        let active_action = snapshot
            .player_gameplay
            .as_ref()
            .and_then(|pg| pg.available_actions.first())
            .map(|a| a.action_id.as_str());
        let has_delegation = !facts.delegation_authorizations.is_empty();
        let consumes = infer_consumed_secondary_metrics_for_action(active_action, has_delegation);
        let dilemma_inbox = build_dilemma_inbox_view(&DilemmaInboxProjectionInputV1 {
            state: runtime_state,
            retained_domain_events: &facts.retained_domain_events,
            journal_evicted_count: facts.journal_evicted_count,
            earliest_retained_event_seq_override: facts.earliest_retained_event_seq,
            latest_known_event_seq_override: facts.latest_retained_event_seq,
            authoritative_live_owner_id: owner_override,
            caller_owner_id: snapshot_player_id,
            controlled_agent_id: snapshot_bound_agent_id,
            last_acknowledged_seq: Some(0),
            standing_policies: &facts.standing_policies,
            delegation_authorizations: &facts.delegation_authorizations,
            committed_receipts: &committed_receipts,
            receipt_refs: &facts.receipt_refs,
        });
        let starter_cognitive_folding =
            build_starter_cognitive_folding_view(&StarterCognitiveFoldingInputV1 {
                state: runtime_state,
                authoritative_live_owner_id: owner_override,
                caller_owner_id: snapshot_player_id,
                controlled_agent_id: snapshot_bound_agent_id,
                is_starter_session: true,
                selected_candidate_consumes: &consumes,
                delegation_authorizations: &facts.delegation_authorizations,
                standing_policies: &facts.standing_policies,
                committed_receipts: &committed_receipts,
                retained_domain_events: &facts.retained_domain_events,
                requester_transit_job_ids: &[],
            });
        let is_authorized_owner = snapshot_player_id.is_some()
            && snapshot_bound_agent_id.is_some()
            && facts.live_owner_id.as_deref() == snapshot_player_id;
        let projection = PlayerFlywheelReadProjectionV1 {
            standing_policies: if is_authorized_owner {
                facts.standing_policies
            } else {
                Vec::new()
            },
            standing_policy_events: if is_authorized_owner {
                facts.standing_policy_events
            } else {
                Vec::new()
            },
            dilemma_inbox,
            starter_cognitive_folding,
        };
        if let Ok(mut guard) = projection_cache().lock() {
            if guard.len() >= MAX_CACHED_SNAPSHOT_PROJECTIONS {
                guard.pop_front();
            }
            guard.push_back((fp, projection));
        }
    }
}

fn map_policy_error(
    req_id: String,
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
    AgencyControlResponse::error(req_id, code, detail)
}
