use super::ViewerRuntimeLiveServer;
use super::agency_control::AgencyControlResponse;
use crate::flywheel_projection::{
    HostAgentFlywheelFactsV1, collect_host_agent_flywheel_facts,
    infer_consumed_secondary_metrics_for_action,
};
use crate::simulator_archive::persist::PlayerFlywheelReadProjectionV1;
use oasis7_agent_api::dilemma_projection::DilemmaInboxView;
use oasis7_agent_api::standing_policy::{
    PolicyHardGuardrails, StandingPolicyLifecycleEventV1 as SpEv, StandingPolicyV1,
};
use oasis7_agent_api::world_quote::AgentDelegationAuthorizationV1;
use oasis7_runtime::{
    DomainEvent, StandingPolicyControlDispositionV1 as Disp, StandingPolicyControlStageV1 as Stage,
    StandingPolicyReplayMatchV1 as Replay,
};
use oasis7_world_gameplay_projection::{
    dilemma_inbox::*, outcome_dispatch::*, preflight_intent_echo::*, starter_cognitive_folding::*,
};
use oasis7_world_state::{
    MaterialStack, WorldState, standing_policy::StandingPolicyAgencyControlRequestV1,
};
use std::collections::BTreeMap;

#[path = "flywheel_fleet_projection.rs"]
mod flywheel_fleet_projection;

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
        let seq = self
            .world
            .local_world()
            .map(super::latest_runtime_event_seq)
            .unwrap_or(0);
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
            .read_world()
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
        let mut next = self.world.read_world().clone();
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
            let _ = self.world.replace_local_world(next);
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
            self.world
                .local_world()
                .map(|world| collect_host_agent_flywheel_facts(world, agent_id))
                .unwrap_or_default()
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
        let durable_ack =
            f.standing_policy_events
                .iter()
                .fold(None, |acc: Option<u64>, ev| match ev {
                    SpEv::StandingPolicyCreated { event_seq, .. }
                    | SpEv::StandingPolicyPaused { event_seq, .. }
                    | SpEv::StandingPolicyResumed { event_seq, .. }
                    | SpEv::StandingPolicyRevoked { event_seq, .. } => {
                        Some(acc.map_or(*event_seq, |cur| cur.max(*event_seq)))
                    }
                    _ => acc,
                });
        let latest_rev = self
            .world
            .local_world()
            .map(super::latest_runtime_event_seq)
            .unwrap_or(0)
            .max(f.latest_retained_event_seq.unwrap_or(0));
        let harvest_ack_seq = if self.chain_link_enabled() {
            player_id
                .zip(agent_id)
                .and_then(|(p, a)| self.published_owner_ack(p, a))
        } else {
            let mem_ack = player_id.zip(agent_id).and_then(|(p, a)| {
                self.owner_acknowledged_event_seq
                    .get(&(
                        self.config.world_id.clone(),
                        self.reorg_epoch,
                        p.into(),
                        a.into(),
                    ))
                    .copied()
            });
            match (mem_ack, durable_ack) {
                (None, None) => None,
                (m, d) => {
                    let best = m.unwrap_or(0).max(d.unwrap_or(0));
                    Some(best.min(latest_rev))
                }
            }
        };
        let ack_seq = harvest_ack_seq.unwrap_or(0);
        let base_dilemma_inbox = build_dilemma_inbox_view(&DilemmaInboxProjectionInputV1 {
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
        let owned_fleet_ids =
            flywheel_fleet_projection::owned_fleet_agent_ids(runtime_state, player_id, agent_id);
        let fleet_candidates: Vec<_> = base_dilemma_inbox
            .cards
            .iter()
            .cloned()
            .map(|card| {
                let idle_epochs_elapsed =
                    runtime_state
                        .agent_claims
                        .get(&card.agent_id)
                        .map_or(0, |claim| {
                            if claim.idle_warning_emitted_at_epoch.is_some() {
                                u32::try_from(claim.idle_warning_epochs).unwrap_or(u32::MAX)
                            } else {
                                0
                            }
                        });
                let display_callsign_or_id = card.agent_id.clone();
                oasis7_world_gameplay_projection::fleet_coordination::FleetDilemmaCandidateV1 {
                    card,
                    display_callsign_or_id,
                    idle_epochs_elapsed,
                }
            })
            .collect();
        let dilemma_inbox = flywheel_fleet_projection::apply_fleet_dilemma_priority(
            base_dilemma_inbox,
            player_id,
            &owned_fleet_ids,
            fleet_candidates,
        );
        let _active_fleet_role = agent_id.map(|aid| {
            let stationed_factory = f
                .standing_policies
                .iter()
                .find(|p| p.agent_id == aid)
                .map(|p| p.target_scope.object_id.as_str());
            flywheel_fleet_projection::derive_agent_fleet_role(
                runtime_state,
                aid,
                stationed_factory,
            )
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
        let subsurface = super::flywheel_subsurface_projection::project_subsurface_host_facts(
            runtime_state,
            agent_id,
            own,
        );
        let (next_dispatch_cliffhanger, async_relief_echoes) =
            super::flywheel_cliffhanger_relief::build_cliffhanger_and_relief(
                runtime_state,
                latest_rev,
                owner_ov,
                player_id,
                agent_id,
                &standing_policies,
                own,
            );
        let relief_refs: Vec<String> = async_relief_echoes
            .iter()
            .filter_map(|e| e.get("settlement_id").and_then(serde_json::Value::as_str))
            .map(|id| format!("relief_beacon:{id}"))
            .collect();
        let (latest_outcome_dispatch, harvest_unpack_header) = if own {
            build_outcome_dispatch_and_harvest(
                runtime_state,
                agent_id.unwrap_or(""),
                latest_rev,
                harvest_ack_seq,
                starter_cognitive_folding.owner_electricity,
                &standing_policies,
                &standing_policy_events,
                &f.retained_domain_events,
                &dilemma_inbox,
                &relief_refs,
                own,
                &subsurface,
            )
        } else {
            (None, None)
        };
        let agent_service_record = super::flywheel_service_record::build_agent_service_record_view(
            runtime_state,
            agent_id,
            player_id,
            own,
            &f.retained_domain_events,
            starter_cognitive_folding.owner_electricity,
            &standing_policies,
        );
        pg.flywheel = Some(Box::new(PlayerFlywheelReadProjectionV1 {
            standing_policies,
            standing_policy_events,
            delegation_authorizations,
            dilemma_inbox,
            starter_cognitive_folding,
            preflight_intent_echo,
            preflight_intent_echo_presets,
            latest_outcome_dispatch,
            harvest_unpack_header,
            subsurface_pocket_reveals: subsurface.pocket_reveals,
            subsurface_site_masks: subsurface.site_masks,
            agent_service_record,
            next_dispatch_cliffhanger,
            async_relief_echoes,
        }));
    }
}

#[allow(clippy::too_many_arguments)]
fn build_outcome_dispatch_and_harvest(
    runtime_state: &WorldState,
    agent_id: &str,
    evaluated_at_world_revision: u64,
    last_acknowledged_seq: Option<u64>,
    electricity_after: u64,
    standing_policies: &[StandingPolicyV1],
    standing_policy_events: &[SpEv],
    retained_domain_events: &[(u64, DomainEvent)],
    inbox: &DilemmaInboxView,
    relief_receipt_refs: &[String],
    caller_is_authorized_owner: bool,
    subsurface: &super::flywheel_subsurface_projection::SubsurfaceHostProjection,
) -> (Option<serde_json::Value>, Option<serde_json::Value>) {
    let active_guardrails = standing_policies
        .iter()
        .find(|p| p.status.is_active())
        .or_else(|| standing_policies.first())
        .map(|p| p.guardrails)
        .unwrap_or(DEFAULT_PREFLIGHT_GUARDRAILS);
    let escalated = standing_policy_events
        .iter()
        .any(|ev| matches!(ev, SpEv::StandingPolicyEscalated { .. }));
    let ctx = super::flywheel_counterfactual_context::build_counterfactual_outcome_context(
        runtime_state,
        agent_id,
        electricity_after,
        standing_policies,
        active_guardrails,
        DEFAULT_PREFLIGHT_GUARDRAILS,
        escalated,
        retained_domain_events,
        subsurface.any_output_buffer_held,
    );
    let mut all_totals: BTreeMap<String, i64> = BTreeMap::new();
    let mut all_refs = Vec::new();
    let mut post_totals: BTreeMap<String, i64> = BTreeMap::new();
    let mut post_refs = Vec::new();
    let ack_floor = last_acknowledged_seq.unwrap_or(u64::MAX);
    for (seq, event) in retained_domain_events {
        if let DomainEvent::RecipeCompleted {
            requester_agent_id,
            job_id,
            produce,
            byproducts,
            ..
        } = event
            && requester_agent_id == agent_id
        {
            let receipt_ref = format!("recipe_receipt:{job_id}");
            all_refs.push(receipt_ref.clone());
            if *seq > ack_floor {
                post_refs.push(receipt_ref);
            }
            for s in produce
                .iter()
                .chain(byproducts.iter())
                .filter(|s| s.amount > 0)
            {
                *all_totals.entry(s.kind.clone()).or_insert(0) += s.amount;
                if *seq > ack_floor {
                    *post_totals.entry(s.kind.clone()).or_insert(0) += s.amount;
                }
            }
        }
    }
    if subsurface.any_revealed {
        all_refs.extend(subsurface.receipt_refs.iter().cloned());
        post_refs.extend(subsurface.receipt_refs.iter().cloned());
        for s in &subsurface.bonus_stacks {
            *all_totals.entry(s.kind.clone()).or_insert(0) += s.amount;
            *post_totals.entry(s.kind.clone()).or_insert(0) += s.amount;
        }
    }
    let relief_beacon_ack_count = relief_receipt_refs.len() as u64;
    if !relief_receipt_refs.is_empty() {
        all_refs.extend(relief_receipt_refs.iter().cloned());
        if last_acknowledged_seq.is_some() {
            post_refs.extend(relief_receipt_refs.iter().cloned());
        }
    }
    let to_stacks = |m: BTreeMap<String, i64>| -> Vec<MaterialStack> {
        m.into_iter()
            .filter(|(_, a)| *a != 0)
            .map(|(k, a)| MaterialStack::new(k, a))
            .collect()
    };
    let make_dispatch = |stacks: Vec<MaterialStack>, refs: Vec<String>| {
        let receipt_id = refs.last().map(String::as_str).unwrap_or("settled:window");
        derive_outcome_dispatch(&OutcomeDispatchInputV1 {
            receipt_id,
            evaluated_at_world_revision,
            net_outcome_stacks: &stacks,
            electricity_net_delta: 0,
            settled_receipt_refs: &refs,
            risk_posture: ctx.risk_posture,
            active_guardrails,
            subsurface_pocket_revealed: subsurface.any_revealed,
            crisis_window_weathered: ctx.crisis_window_weathered,
            beacon_relief_fulfilled: relief_beacon_ack_count > 0,
            guardrail_halted_before_collapse: escalated,
            output_container_full: ctx.output_container_full,
            output_buffer_held: ctx.output_buffer_held,
            durability_ppm_after: ctx.durability_ppm_after,
            durability_loss_ppm_actual: ctx.durability_loss_ppm_actual,
            electricity_after,
            electricity_transfer_or_build_threshold: ctx.electricity_transfer_or_build_threshold,
            transit_loss_units_actual: 0,
            output_container_used_units: ctx.output_container_used_units,
            output_container_capacity_units: ctx.output_container_capacity_units,
            unguarded_baseline: ctx.unguarded_baseline,
        })
    };
    let latest_dispatch =
        (!all_refs.is_empty()).then(|| make_dispatch(to_stacks(all_totals), all_refs));
    let dispatches_since_ack: Vec<OutcomeDispatchV1> =
        if last_acknowledged_seq.is_some() && !post_refs.is_empty() {
            vec![make_dispatch(to_stacks(post_totals), post_refs)]
        } else {
            Vec::new()
        };
    let harvest = derive_harvest_unpack_header(&HarvestUnpackHeaderInputV1 {
        inbox,
        caller_is_authorized_owner,
        last_acknowledged_seq,
        dispatches_since_ack: &dispatches_since_ack,
        relief_beacon_ack_count,
    });
    (
        latest_dispatch.and_then(|d| serde_json::to_value(d).ok()),
        harvest.and_then(|h| serde_json::to_value(h).ok()),
    )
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
