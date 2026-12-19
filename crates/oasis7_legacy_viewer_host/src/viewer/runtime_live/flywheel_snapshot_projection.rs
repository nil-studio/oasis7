use super::agency_control::AgencyControlResponse;
use super::{ViewerResponse, ViewerRuntimeLiveServer, WorldSnapshot};
use oasis7_agent_api::standing_policy::StandingPolicyLifecycleEventV1 as SpEv;
use oasis7_runtime::{
    StandingPolicyControlDispositionV1 as Disp, StandingPolicyControlStageV1 as Stage,
    StandingPolicyReplayMatchV1 as Replay,
};
use oasis7_runtime_host::flywheel_projection::{
    HostAgentFlywheelFactsV1, collect_host_agent_flywheel_facts,
    infer_consumed_secondary_metrics_for_action,
};
use oasis7_world_projection::{dilemma_inbox::*, starter_cognitive_folding::*};
use oasis7_world_state::{WorldState, standing_policy::StandingPolicyAgencyControlRequestV1};
use std::collections::{VecDeque, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};
use std::sync::{Mutex, OnceLock};

type ProjectionCache = Mutex<VecDeque<(u64, PlayerFlywheelReadProjectionV1)>>;
fn cache() -> &'static ProjectionCache {
    static C: OnceLock<ProjectionCache> = OnceLock::new();
    C.get_or_init(|| Mutex::new(VecDeque::with_capacity(64)))
}
fn err(id: String, code: &str, msg: impl Into<String>) -> AgencyControlResponse {
    AgencyControlResponse::error(id, code, msg)
}
fn fp_of(s: &WorldSnapshot) -> Option<u64> {
    let pg = s.player_gameplay.as_ref()?;
    let mut h = DefaultHasher::new();
    (s.time, s.next_event_id, s.next_action_id, s.journal_len).hash(&mut h);
    serde_json::to_vec(pg).ok().hash(&mut h);
    serde_json::to_vec(&s.runtime_snapshot).ok().hash(&mut h);
    Some(h.finish())
}
pub(super) fn cache_snapshot_flywheel_projection(
    s: &WorldSnapshot,
    p: PlayerFlywheelReadProjectionV1,
) {
    if let (Some(k), Ok(mut g)) = (fp_of(s), cache().lock()) {
        if g.len() >= 64 {
            g.pop_front();
        }
        g.push_back((k, p));
    }
}
pub(super) fn lookup_snapshot_flywheel_projection_for_response(
    r: &ViewerResponse,
) -> Option<PlayerFlywheelReadProjectionV1> {
    let (ViewerResponse::Snapshot { snapshot } | ViewerResponse::ScopeSnapshot { snapshot, .. }) =
        r
    else {
        return None;
    };
    let k = fp_of(snapshot)?;
    cache()
        .lock()
        .ok()?
        .iter()
        .rev()
        .find(|(x, _)| *x == k)
        .map(|(_, v)| v.clone())
}

impl ViewerRuntimeLiveServer {
    pub(super) fn advance_owner_acknowledged_seq(&mut self, pid: &str, aid: &str) {
        let (pid, aid) = (pid.trim(), aid.trim());
        if !pid.is_empty() && !aid.is_empty() {
            let seq = super::latest_runtime_event_seq(&self.world);
            let k = (
                self.config.world_id.clone(),
                self.reorg_epoch,
                pid.into(),
                aid.into(),
            );
            let cur = self.owner_acknowledged_event_seq.entry(k).or_insert(0);
            *cur = (*cur).max(seq);
        }
    }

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
        let replay = self
            .world
            .signed_standing_policy_control_replay(&req, &self.current_owner_authority());
        match replay {
            Ok(Replay::ExactReplay(r)) => {
                self.advance_owner_acknowledged_seq(&req.player_id, &req.agent_id);
                return AgencyControlResponse::success(
                    id,
                    serde_json::to_value(*r).unwrap_or_default(),
                );
            }
            Ok(Replay::IdentityConflict) => {
                return err(id, "policy_identity_conflict", "request_id conflict");
            }
            Ok(Replay::NoMatch) => {}
            Err(e) => return map_err(id, e.stage, &format!("{:?}", e.source)),
        }
        let nonce = req.auth.as_ref().map_or(0, |p| p.nonce);
        if !ro
            && let Err(m) = self
                .llm_sidecar
                .validate_player_auth_nonce(&req.player_id, nonce)
        {
            return err(id, "auth_nonce_replay", m);
        }
        let mut next = self.world.clone();
        let applied =
            next.apply_signed_standing_policy_control(&req, &self.current_owner_authority());
        let out = match applied {
            Ok(r) => r,
            Err(e) => return map_err(id, e.stage, &format!("{:?}", e.source)),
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
            && matches!(out.disposition, Disp::Applied | Disp::ReadOnlyReconciled)
        {
            self.world = next;
        }
        self.advance_owner_acknowledged_seq(&req.player_id, &req.agent_id);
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
        let durable_ack = f.standing_policy_events.iter().fold(0, |acc, ev| match ev {
            SpEv::StandingPolicyCreated { event_seq, .. }
            | SpEv::StandingPolicyPaused { event_seq, .. }
            | SpEv::StandingPolicyResumed { event_seq, .. }
            | SpEv::StandingPolicyRevoked { event_seq, .. } => acc.max(*event_seq),
            _ => acc,
        });
        let mem_ack = player_id
            .zip(agent_id)
            .and_then(|(p, a)| {
                self.owner_acknowledged_event_seq
                    .get(&(
                        self.config.world_id.clone(),
                        self.reorg_epoch,
                        p.into(),
                        a.into(),
                    ))
                    .copied()
            })
            .unwrap_or(0);
        let ack_seq = mem_ack.max(durable_ack).min(
            super::latest_runtime_event_seq(&self.world)
                .max(f.latest_retained_event_seq.unwrap_or(0)),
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
            last_acknowledged_seq: Some(ack_seq),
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
                .and_then(|a| runtime_state.agents.get(a)?.intent.as_ref())
                .filter(|i| pi_id == Some(&i.intent_id))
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

fn map_err(id: String, stage: Stage, detail: &str) -> AgencyControlResponse {
    let code = match stage {
        Stage::Authentication => "auth_proof_invalid",
        Stage::Scope => "policy_scope_invalid",
        Stage::Identity => "policy_identity_conflict",
        Stage::NotFound => "policy_not_found",
        Stage::Revision => "policy_revision_stale",
        Stage::Apply => "policy_control_rejected",
    };
    err(id, code, detail)
}
