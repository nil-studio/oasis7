use super::ViewerRuntimeLiveServer;
use super::agency_control::AgencyControlResponse;
use crate::runtime_host::archive::PlayerFlywheelReadProjectionV1;
use oasis7_agent_api::standing_policy::{
    PolicyHardGuardrails, StandingPolicyLifecycleEventV1 as SpEv, StandingPolicyV1,
};
use oasis7_agent_api::world_quote::AgentDelegationAuthorizationV1;
use oasis7_runtime::{
    StandingPolicyControlDispositionV1 as Disp, StandingPolicyControlStageV1 as Stage,
    StandingPolicyReplayMatchV1 as Replay,
};
use oasis7_runtime_host::flywheel_projection::{
    HostAgentFlywheelFactsV1, collect_host_agent_flywheel_facts,
    infer_consumed_secondary_metrics_for_action,
};
use oasis7_world_projection::{
    dilemma_inbox::*, preflight_intent_echo::*, starter_cognitive_folding::*,
};
use oasis7_world_state::{WorldState, standing_policy::StandingPolicyAgencyControlRequestV1};

const DEFAULT_PREFLIGHT_GUARDRAILS: PolicyHardGuardrails = PolicyHardGuardrails {
    electricity_floor: 10,
    max_batch_per_job: 4,
    max_transit_loss_bps: 500,
    min_durability_ppm: 200_000,
};

fn err(id: String, code: &str, msg: impl Into<String>) -> AgencyControlResponse {
    AgencyControlResponse::error(id, code, msg)
}

impl ViewerRuntimeLiveServer {
    // A service cursor can advance across events the player cannot see.
    // Only an event from this owner's published window can advance their ACK.
    fn visible_owner_event(&self, pid: &str, aid: &str) -> Option<u64> {
        let view = self.published_verified_service_view()?;
        let key = self.session_policy.active_session_public_key(pid)?;
        self.session_policy
            .validate_known_session_key(pid, key)
            .ok()?;
        if view.version().visibility_scope.strip_prefix("agent:") != Some(aid)
            || self.published_canonical_session_agent(pid, key).as_deref() != Some(aid)
        {
            return None;
        }
        let event = view.projection().events.iter().rev().find(|event| {
            matches!(&event.body, crate::runtime::WorldEventBody::Domain(domain)
                if domain.agent_id() == Some(aid))
        })?;
        Some(event.id)
    }

    pub(super) fn advance_owner_acknowledged_seq(&mut self, pid: &str, aid: &str) {
        let (pid, aid) = (pid.trim(), aid.trim());
        if pid.is_empty() || aid.is_empty() {
            return;
        }
        if self.chain_link_enabled() {
            if let Some(seq) = self.visible_owner_event(pid, aid)
                && let Some(publication) = self.published_recovery_projection.as_mut()
            {
                publication.visible_owner_ack = Some(seq);
            }
            return;
        }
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

    pub(super) fn published_owner_ack(&self, pid: &str, aid: &str) -> Option<u64> {
        let acknowledged = self
            .published_recovery_projection
            .as_ref()?
            .visible_owner_ack?;
        (self.visible_owner_event(pid, aid)? == acknowledged).then_some(acknowledged)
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

    pub(super) fn attach_snapshot_flywheel_projection(
        &self,
        runtime_state: &WorldState,
        player_id: Option<&str>,
        agent_id: Option<&str>,
        pg: &mut crate::simulator::PlayerGameplaySnapshot,
    ) {
        let f = if self.chain_link_enabled() {
            HostAgentFlywheelFactsV1::default()
        } else {
            collect_host_agent_flywheel_facts(&self.world, agent_id)
        };
        let receipts: Vec<DilemmaCommittedReceiptV1> =
            serde_json::from_value(serde_json::to_value(&f.committed_receipts).unwrap_or_default())
                .unwrap_or_default();
        let live_owner_id = f.live_owner_id.clone();
        let owner_ov = f.live_owner_resolved.then_some(live_owner_id.as_deref());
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
        let ack_seq = if self.chain_link_enabled() {
            player_id
                .zip(agent_id)
                .and_then(|(p, a)| self.published_owner_ack(p, a))
                .unwrap_or(0)
        } else {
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
            mem_ack.max(durable_ack).min(
                super::latest_runtime_event_seq(&self.world)
                    .max(f.latest_retained_event_seq.unwrap_or(0)),
            )
        };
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
        if let Some(primary) = &mut pg.primary_intent {
            primary.request_digest = if own {
                agent_id
                    .and_then(|a| runtime_state.agents.get(a)?.intent.as_ref())
                    .filter(|i| primary.intent_id.as_deref() == Some(i.intent_id.as_str()))
                    .map(|i| i.request_digest.clone())
            } else {
                None
            };
        }
        let (standing_policies, standing_policy_events, delegation_authorizations) = if own {
            (
                f.standing_policies,
                f.standing_policy_events,
                f.delegation_authorizations,
            )
        } else {
            (Vec::new(), Vec::new(), Vec::new())
        };
        let latest_rev = super::latest_runtime_event_seq(&self.world)
            .max(f.latest_retained_event_seq.unwrap_or(0));
        let (preflight_intent_echo, preflight_intent_echo_presets) = if own {
            build_preflight_intent_echo_presets(
                runtime_state,
                latest_rev,
                owner_ov,
                player_id,
                agent_id,
                pg.primary_intent
                    .as_ref()
                    .and_then(|p| p.message.as_deref()),
                act,
                &standing_policies,
                &delegation_authorizations,
            )
        } else {
            (None, None)
        };
        pg.flywheel = Some(Box::new(PlayerFlywheelReadProjectionV1 {
            standing_policies,
            standing_policy_events,
            delegation_authorizations,
            dilemma_inbox,
            starter_cognitive_folding,
            preflight_intent_echo,
            preflight_intent_echo_presets,
        }));
    }
}

#[allow(clippy::too_many_arguments)]
fn build_preflight_intent_echo_presets(
    state: &WorldState,
    evaluated_at_world_revision: u64,
    authoritative_live_owner_id: Option<Option<&str>>,
    caller_owner_id: Option<&str>,
    controlled_agent_id: Option<&str>,
    raw_goal_text: Option<&str>,
    target_action_hint: Option<&str>,
    standing_policies: &[StandingPolicyV1],
    delegation_authorizations: &[AgentDelegationAuthorizationV1],
) -> (Option<serde_json::Value>, Option<serde_json::Value>) {
    let active_policy = standing_policies
        .iter()
        .find(|p| p.status.is_active())
        .or_else(|| standing_policies.first());
    let base_guardrails = active_policy
        .map(|p| p.guardrails)
        .unwrap_or(DEFAULT_PREFLIGHT_GUARDRAILS);
    let stop_condition = active_policy.map(|p| &p.stop_condition);
    let delegation_authorization = active_policy
        .and_then(|p| {
            delegation_authorizations
                .iter()
                .find(|a| a.grant.grant_id == p.bound_grant_id)
        })
        .or_else(|| delegation_authorizations.first());
    let derive = |risk_posture| {
        serde_json::to_value(derive_preflight_intent_echo(&PreFlightIntentEchoInputV1 {
            state,
            evaluated_at_world_revision,
            authoritative_live_owner_id,
            caller_owner_id,
            controlled_agent_id,
            raw_goal_text,
            target_action_hint,
            base_guardrails,
            risk_posture,
            stop_condition,
            delegation_authorization,
        }))
        .ok()
    };
    let halt = derive(RiskPosturePresetV1::HaltOnRisk);
    let balanced = derive(RiskPosturePresetV1::Balanced);
    let sprint = derive(RiskPosturePresetV1::SprintToCap);
    let presets = match (halt, balanced.clone(), sprint) {
        (Some(h), Some(b), Some(s)) => Some(serde_json::json!({
            "halt_on_risk": h,
            "balanced": b,
            "sprint_to_cap": s,
        })),
        _ => None,
    };
    (balanced, presets)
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
