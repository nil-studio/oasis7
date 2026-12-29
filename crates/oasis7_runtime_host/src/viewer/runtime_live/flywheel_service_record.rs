//! Host projection helper for fact-derived agent service record badges and
//! `(agent_id, owner_generation)` `owner_private` custom callsign isolation.

use super::ViewerRuntimeLiveServer;
use super::agency_control::{AGENCY_CONTROL_REQUEST_TYPE, AgencyControlResponse};
use crate::viewer::auth::verify_agency_control_auth_proof;
use oasis7_agent_api::spatial_beacon::{FragmentMaterialKind, SpatialCrisisStatusV2};
use oasis7_agent_api::standing_policy::StandingPolicyV1;
use oasis7_runtime::DomainEvent;
use oasis7_world_state::WorldState;
use oasis7_world_state::agent_service_record::{
    AgentServiceBadgeStateV1, DEFAULT_CLUTCH_ELECTRICITY_THRESHOLD, ServiceBadgeReplayContextV1,
    callsign_storage_key, derive_service_badges_from_domain_events,
};
use serde_json::{Value, json};

fn merge_badge_state(p: &mut AgentServiceBadgeStateV1, d: &AgentServiceBadgeStateV1) {
    p.first_ingot_founder_tick = match (p.first_ingot_founder_tick, d.first_ingot_founder_tick) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    p.high_radiation_completions = p
        .high_radiation_completions
        .max(d.high_radiation_completions);
    p.low_battery_clutch_returns = p
        .low_battery_clutch_returns
        .max(d.low_battery_clutch_returns);
    p.zero_loss_courier_streak = p.zero_loss_courier_streak.max(d.zero_loss_courier_streak);
    p.best_zero_loss_courier_streak = p
        .best_zero_loss_courier_streak
        .max(d.best_zero_loss_courier_streak);
}

fn has_live_radiation_hazard(state: &WorldState) -> bool {
    state.spatial_beacon_registry().is_ok_and(|reg| {
        reg.spatial_crises_v2
            .values()
            .any(|c| c.status == SpatialCrisisStatusV2::Active)
            || reg
                .site_environments
                .values()
                .any(|e| e.material == FragmentMaterialKind::Metal)
    })
}

fn resolve_clutch_threshold(policies: &[StandingPolicyV1]) -> i64 {
    policies
        .iter()
        .find_map(|p| {
            let f = p.guardrails.electricity_floor;
            (f > 0).then(|| i64::try_from(f).unwrap_or(i64::MAX))
        })
        .unwrap_or(DEFAULT_CLUTCH_ELECTRICITY_THRESHOLD)
}

fn str_field<'a>(o: &'a Value, k: &str) -> &'a str {
    o.get(k).and_then(Value::as_str).unwrap_or_default()
}

impl ViewerRuntimeLiveServer {
    pub(super) fn handle_service_record_control_request(
        &mut self,
        v: Value,
    ) -> AgencyControlResponse {
        let (id, pid, pk, aid, wid) = (
            str_field(&v, "request_id"),
            str_field(&v, "player_id"),
            str_field(&v, "public_key"),
            str_field(&v, "agent_id"),
            str_field(&v, "world_id"),
        );
        let err = |c, m: &str| AgencyControlResponse::error(id, c, m);
        if self.chain_link_enabled() {
            return err("canonical_agency_control_unavailable", "standalone only");
        }
        if str_field(&v, "type") != AGENCY_CONTROL_REQUEST_TYPE
            || id.trim().is_empty()
            || id.len() > 256
        {
            return err("invalid_request", "request identity is invalid");
        }
        if self.resolve_authoritative_recovery_write_fence().is_err()
            || self.authoritative_recovery_write_fence.is_some()
        {
            return err("runtime_recovery_fenced", "controls fenced during recovery");
        }
        let epoch = v.get("reorg_epoch").and_then(Value::as_u64).unwrap_or(0);
        if wid != self.config.world_id || epoch != self.reorg_epoch {
            return err("stale_world_position", "world or reorg epoch not current");
        }
        let Some(cmd) = v.get("command") else {
            return err("invalid_request", "missing command");
        };
        let Some(callsign) = cmd.get("custom_callsign").and_then(Value::as_str) else {
            return err("invalid_request", "custom_callsign string required");
        };
        let Some(Ok(proof)) = v.get("auth").map(|p| serde_json::from_value(p.clone())) else {
            return err("auth_proof_required", "owner auth proof required");
        };
        let ver = match verify_agency_control_auth_proof(id, pid, pk, aid, wid, epoch, cmd, &proof)
        {
            Ok(v) => v,
            Err(m) => return err("auth_proof_invalid", &m),
        };
        if let Err(m) = self
            .session_policy
            .validate_known_session_key(&ver.player_id, &ver.public_key)
        {
            return err("player_session_invalid", &m);
        }
        if super::control_plane::ensure_agent_player_access_runtime(
            self.world.read_world(),
            &self.llm_sidecar,
            aid,
            &ver.player_id,
            Some(&ver.public_key),
        )
        .is_err()
            || self
                .world
                .local_world()
                .and_then(|world| world.current_agent_owner(aid))
                .is_none_or(|c| c.player_id != ver.player_id)
        {
            return err("agent_control_forbidden", "player is not current owner");
        }
        if let Err(m) = self
            .llm_sidecar
            .validate_player_auth_nonce(&ver.player_id, ver.nonce)
        {
            return err("auth_nonce_replay", &m);
        }
        let Some(local_world) = self.world.local_world_mut() else {
            return err(
                "canonical_agency_control_unavailable",
                "local callsign mutation is unavailable in WorldService mirror mode",
            );
        };
        let Ok(sanitized) = local_world.apply_owner_custom_callsign(aid, &ver.player_id, callsign)
        else {
            return err("invalid_request", "callsign rejected");
        };
        if let Err(m) = self
            .llm_sidecar
            .consume_player_auth_nonce(&ver.player_id, ver.nonce)
        {
            return err("auth_nonce_replay", &m);
        }
        self.advance_owner_acknowledged_seq(&ver.player_id, aid);
        AgencyControlResponse::success(
            id,
            json!({ "agent_id": aid, "visible_custom_callsign": sanitized }),
        )
    }
}

pub(super) fn build_agent_service_record_view(
    runtime_state: &WorldState,
    agent_id: Option<&str>,
    player_id: Option<&str>,
    own: bool,
    retained_domain_events: &[(u64, DomainEvent)],
    owner_electricity: u64,
    standing_policies: &[StandingPolicyV1],
) -> Option<serde_json::Value> {
    let aid = agent_id?.trim();
    if aid.is_empty() {
        return None;
    }
    let canonical_label = format!("Agent {aid}");
    let mut view = runtime_state.project_agent_service_record_for_audience(
        aid,
        &canonical_label,
        player_id,
        own,
    );
    if !own {
        view.visible_custom_callsign = None;
    } else if view.visible_custom_callsign.is_none()
        && runtime_state.resolve_live_agent_ownership(aid).is_none()
        && let Some(pid) = player_id
        && runtime_state
            .starter_oc_claims
            .get(aid)
            .is_some_and(|c| c.player_id == pid)
        && let Ok(reg) = runtime_state.agent_service_record_registry()
        && let Some(rec) = reg
            .callsigns_by_generation
            .get(&callsign_storage_key(aid, 0))
        && rec.owner_id == pid
        && rec.owner_generation == 0
    {
        view.visible_custom_callsign = Some(rec.custom_callsign.clone());
    }
    if !retained_domain_events.is_empty() {
        let ctx = ServiceBadgeReplayContextV1 {
            tick: 0,
            active_radiation_hazard: has_live_radiation_hazard(runtime_state),
            agent_electricity_after: i64::try_from(owner_electricity).ok(),
            clutch_electricity_threshold: resolve_clutch_threshold(standing_policies),
            transfer_transit_loss_qty: 0,
        };
        let paired: Vec<(DomainEvent, ServiceBadgeReplayContextV1)> = retained_domain_events
            .iter()
            .map(|(seq, ev)| {
                (
                    ev.clone(),
                    ServiceBadgeReplayContextV1 { tick: *seq, ..ctx },
                )
            })
            .collect();
        let derived = derive_service_badges_from_domain_events(aid, &paired);
        if !derived.is_empty() {
            merge_badge_state(&mut view.badge_state, &derived);
            view.badges = view.badge_state.to_badges();
        }
    }
    serde_json::to_value(view).ok()
}
