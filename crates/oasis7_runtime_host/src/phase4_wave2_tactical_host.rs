//! Host-side shared `<= 8,192 B` `TacticalDigestV1` adapter bridging `WorldState` and
//! `game_read_api` observation payloads through `oasis7_world_gameplay_projection` (`#11109`).

use std::collections::BTreeMap;

use oasis7_agent_api::phase4_playability_escort::classify_power_runway_band;
use oasis7_agent_api::phase4_veteran_corridor_reputation::{
    DoctrineCardStateV1, OperationalDoctrineKindV1, TacticalDigestV1, TacticalDilemmaPinV1,
    TacticalFleetStatusSummaryV1, TacticalReportTripletV1, TacticalWindowCountdownV1,
};
use oasis7_agent_api::spatial_beacon::{
    CrisisRuleModifier, M4_SPATIAL_BEACON_STATE_KEY, SpatialBeaconRegistryV1, SpatialCrisisStatusV2,
};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_world_gameplay_projection::tactical_digest_projection::{
    TacticalDigestMilestoneCandidateV1, TacticalDigestProjectionInputV1,
    project_shared_tactical_digest_v1,
};
use oasis7_world_state::frontier_survey_ledger::{
    FrontierSurveyLedgerV1, M4_PHASE4_FRONTIER_SURVEY_STATE_KEY as KEY_FR, PioneerWindowLifecycleV1,
};
use oasis7_world_state::merit_reputation_tracks::{
    M4_PHASE4_MERIT_REPUTATION_STATE_KEY as KEY_MR, MeritReputationLedgerV1,
};
use oasis7_world_state::veteran_doctrine_and_corridor::{
    M4_PHASE4_DOCTRINE_CORRIDOR_STATE_KEY as KEY_DC, VeteranDoctrineAndCorridorLedgerV1,
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;

use crate::runtime::{M1_POWER_STORAGE_CAPACITY, M1_STORAGE_POWER_MODULE_ID, WorldState};

#[derive(Debug, Clone)]
pub(crate) struct HostTacticalDigestQuery<'a> {
    pub world_id: &'a str,
    pub subject_agent_id: Option<&'a str>,
    pub is_authorized_owner_or_executor: bool,
    pub since_tick: u64,
    pub idle_cost_per_tick: i64,
}

struct TacticalLedgerSnapshot<'a> {
    dc: Option<&'a VeteranDoctrineAndCorridorLedgerV1>,
    mr: Option<&'a MeritReputationLedgerV1>,
    fr: Option<&'a FrontierSurveyLedgerV1>,
    current_tick: u64,
    storm_countdowns: Vec<TacticalWindowCountdownV1>,
    fleet_status: Vec<TacticalFleetStatusSummaryV1>,
}

#[derive(Debug, Deserialize)]
struct StoragePowerStateView {
    #[serde(default)]
    agents: BTreeMap<String, StoragePowerAgentView>,
}

#[derive(Debug, Deserialize)]
struct StoragePowerAgentView {
    level: i64,
}

fn decode_module_blob<T: DeserializeOwned>(raw: &[u8]) -> Option<T> {
    serde_json::from_slice(raw).ok()
}

fn extract_json_module_bytes(state_val: &Value, key: &str) -> Option<Vec<u8>> {
    let raw = state_val.get("module_states")?.get(key)?;
    if let Some(arr) = raw.as_array() {
        return arr
            .iter()
            .map(|v| v.as_u64().and_then(|n| u8::try_from(n).ok()))
            .collect();
    }
    None
}

fn decode_json_module_entry<T: DeserializeOwned>(state_val: &Value, key: &str) -> Option<T> {
    if let Some(b) = extract_json_module_bytes(state_val, key)
        && let Some(decoded) = decode_module_blob::<T>(&b)
    {
        return Some(decoded);
    }
    let raw = state_val.get("module_states")?.get(key)?;
    serde_json::from_value::<T>(raw.clone()).ok()
}

fn decode_json_spatial_registry(state_val: &Value) -> Option<SpatialBeaconRegistryV1> {
    if let Some(b) = extract_json_module_bytes(state_val, M4_SPATIAL_BEACON_STATE_KEY)
        && let Ok(reg) = SpatialBeaconRegistryV1::decode_bytes(&b)
    {
        return Some(reg);
    }
    let raw = state_val
        .get("module_states")?
        .get(M4_SPATIAL_BEACON_STATE_KEY)?;
    serde_json::from_value::<SpatialBeaconRegistryV1>(raw.clone()).ok()
}

fn storm_countdowns_from_spatial_registry(
    reg: Option<&SpatialBeaconRegistryV1>,
    now: u64,
) -> Vec<TacticalWindowCountdownV1> {
    let Some(reg) = reg else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for c in reg.spatial_crises_v2.values() {
        if c.modifier == CrisisRuleModifier::identity()
            || matches!(c.status, SpatialCrisisStatusV2::Resolved)
            || c.resolved_at_tick.is_some()
        {
            continue;
        }
        if now >= c.forecast_tick && now < c.active_from_tick {
            out.push(TacticalWindowCountdownV1 {
                kind: "storm_warning".into(),
                subject_id: c.crisis_id.clone(),
                remaining_ticks: c.active_from_tick - now,
            });
        } else if now >= c.active_from_tick && now < c.active_until_tick {
            out.push(TacticalWindowCountdownV1 {
                kind: "storm_warning".into(),
                subject_id: c.crisis_id.clone(),
                remaining_ticks: c.active_until_tick - now,
            });
        }
    }
    out
}

fn derive_power_runway_band_label(power_level: i64, idle_cost_per_tick: i64) -> String {
    let clamped_level = power_level.max(0);
    let (survival_ticks, net_delta) = if idle_cost_per_tick > 0 {
        (
            u64::try_from(clamped_level / idle_cost_per_tick).ok(),
            -idle_cost_per_tick,
        )
    } else {
        (None, 0)
    };
    let band = classify_power_runway_band(survival_ticks, net_delta);
    format!("{band:?}").to_ascii_lowercase()
}

fn storage_power_level_from_world_state(state: &WorldState, agent_id: &str) -> Option<i64> {
    let mut keys: Vec<&str> = state
        .module_instances
        .iter()
        .filter(|(_, inst)| inst.active && inst.module_id == M1_STORAGE_POWER_MODULE_ID)
        .map(|(id, _)| id.as_str())
        .collect();
    if keys.is_empty() && state.module_states.contains_key(M1_STORAGE_POWER_MODULE_ID) {
        keys.push(M1_STORAGE_POWER_MODULE_ID);
    }
    keys.sort_unstable();
    for key in keys {
        let Some(raw) = state.module_states.get(key) else {
            continue;
        };
        let parsed = serde_cbor::from_slice::<StoragePowerStateView>(raw)
            .ok()
            .or_else(|| serde_json::from_slice::<StoragePowerStateView>(raw).ok());
        if let Some(level) = parsed.and_then(|m| m.agents.get(agent_id).map(|a| a.level))
            && (0..=M1_POWER_STORAGE_CAPACITY).contains(&level)
        {
            return Some(level);
        }
    }
    None
}

fn storage_power_level_from_json_state(state_val: &Value, agent_id: &str) -> Option<i64> {
    let modules = state_val.get("module_states")?.as_object()?;
    let mut keys = Vec::new();
    if let Some(insts) = state_val.get("module_instances").and_then(Value::as_object) {
        for (id, inst) in insts {
            if inst.get("active").and_then(Value::as_bool) == Some(true)
                && inst.get("module_id").and_then(Value::as_str) == Some(M1_STORAGE_POWER_MODULE_ID)
            {
                keys.push(id.as_str());
            }
        }
    }
    if keys.is_empty() && modules.contains_key(M1_STORAGE_POWER_MODULE_ID) {
        keys.push(M1_STORAGE_POWER_MODULE_ID);
    }
    keys.sort_unstable();
    for key in keys {
        let parsed = if let Some(b) = extract_json_module_bytes(state_val, key) {
            serde_cbor::from_slice::<StoragePowerStateView>(&b)
                .ok()
                .or_else(|| serde_json::from_slice::<StoragePowerStateView>(&b).ok())
        } else {
            modules
                .get(key)
                .and_then(|v| serde_json::from_value::<StoragePowerStateView>(v.clone()).ok())
        };
        if let Some(level) = parsed.and_then(|m| m.agents.get(agent_id).map(|a| a.level))
            && (0..=M1_POWER_STORAGE_CAPACITY).contains(&level)
        {
            return Some(level);
        }
    }
    None
}

fn active_doctrine_role_tag(dc: Option<&VeteranDoctrineAndCorridorLedgerV1>, subj: &str) -> String {
    dc.filter(|l| l.mode.is_active())
        .and_then(|l| l.agent_doctrines.get(subj))
        .and_then(|p| {
            p.cards.values().find(|c| {
                c.owner_generation == p.current_owner_generation
                    && c.state == DoctrineCardStateV1::Active
            })
        })
        .map_or_else(
            || "general_operator".into(),
            |c| format!("{:?}", c.doctrine_kind),
        )
}

fn build_from_ledgers(
    snap: TacticalLedgerSnapshot<'_>,
    query: &HostTacticalDigestQuery<'_>,
) -> Option<TacticalDigestV1> {
    let dc_active = snap.dc.filter(|l| l.mode.is_active());
    let mr_active = snap.mr.filter(|l| l.mode.is_active());
    if dc_active.is_none() && mr_active.is_none() {
        return None;
    }

    let current_tick = snap.current_tick;
    let mut triplets = Vec::new();
    let mut dilemmas = Vec::new();
    let mut countdowns = snap.storm_countdowns;
    let mut milestones = Vec::new();
    let mut unknown_count: u32 = 0;

    if let Some(subj) = query.subject_agent_id {
        if let Some(dc_led) = dc_active {
            if let Some(prof) = dc_led.agent_doctrines.get(subj) {
                unknown_count = prof.frozen_pending_requests_requiring_reconfirm.len() as u32;
                for req_id in prof
                    .frozen_pending_requests_requiring_reconfirm
                    .iter()
                    .take(2)
                {
                    dilemmas.push(TacticalDilemmaPinV1 {
                        dilemma_id: format!("doctrine_reconfirm:{req_id}"),
                        headline: format!(
                            "Reconfirm pending request `{req_id}` after doctrine shift"
                        ),
                        deadline_tick: None,
                    });
                }
                for kind in [
                    OperationalDoctrineKindV1::StormHardenedHauler,
                    OperationalDoctrineKindV1::FrugalSmelterVeteran,
                    OperationalDoctrineKindV1::FrontierScoutInstinct,
                    OperationalDoctrineKindV1::CorridorRelayAnchor,
                ] {
                    let already_unlocked = prof.cards.values().any(|c| {
                        c.owner_generation == prof.current_owner_generation
                            && c.doctrine_kind == kind
                            && c.state != DoctrineCardStateV1::Retired
                    });
                    if !already_unlocked {
                        let have = prof
                            .milestone_receipt_pool
                            .get(&kind)
                            .map_or(0, |s| s.len() as u32);
                        let req = kind.required_milestone_receipts() as u32;
                        if req > 0 && have > 0 && have < req {
                            milestones.push(TacticalDigestMilestoneCandidateV1 {
                                label: format!("{kind:?} ({have}/{req})"),
                                progress_bps: (have * 10_000) / req,
                            });
                        }
                    }
                }
            }

            for (_, del) in dc_led.corridor_delivery_receipts.values() {
                if let Some(cor) = dc_led.corridors.get(&del.corridor_id)
                    && (cor.template.provider_principal_id == subj
                        || cor.template.receiver_principal_id == subj)
                {
                    triplets.push(TacticalReportTripletV1 {
                        receipt_id: del.request_id.clone(),
                        settled_at_tick: del.delivered_at_tick,
                        action_label: format!(
                            "corridor:{}:cp{}",
                            del.corridor_id, del.checkpoint_index
                        ),
                        outcome_label: format!("delivered[{}, {})", del.unit_start, del.unit_end),
                        impact_label: format!("+{} Data", del.paid_to_provider_data),
                    });
                }
            }
            for (req_id, tail) in dc_led.corridor_tail_receipts.values() {
                if let Some(cor) = dc_led.corridors.get(&tail.corridor_id)
                    && (cor.template.provider_principal_id == subj
                        || cor.template.receiver_principal_id == subj)
                {
                    triplets.push(TacticalReportTripletV1 {
                        receipt_id: req_id.clone(),
                        settled_at_tick: tail.settled_at_tick,
                        action_label: format!(
                            "corridor_tail:{}:cp{}",
                            tail.corridor_id, tail.checkpoint_index
                        ),
                        outcome_label: format!("{:?}", tail.disposition),
                        impact_label: format!(
                            "refund={} comp={}",
                            tail.refunded_to_receiver_price_data,
                            tail.compensated_to_receiver_collateral_data
                        ),
                    });
                }
            }
            for cor in dc_led.corridors.values() {
                if cor.template.provider_principal_id == subj
                    || cor.template.receiver_principal_id == subj
                {
                    for cp in &cor.checkpoints {
                        let close = cp
                            .spec
                            .due_at_tick
                            .saturating_add(cor.template.grace_ticks_q);
                        if !cp.tail_closed && close > current_tick {
                            countdowns.push(TacticalWindowCountdownV1 {
                                kind: "corridor_checkpoint".into(),
                                subject_id: format!(
                                    "{}:cp{}",
                                    cor.template.corridor_id, cp.spec.checkpoint_index
                                ),
                                remaining_ticks: close - current_tick,
                            });
                        }
                    }
                }
            }
        }

        if let Some(fr_led) = snap.fr.filter(|l| l.mode.is_active()) {
            for rec in fr_led.pioneer_windows.values() {
                if rec.lifecycle == PioneerWindowLifecycleV1::Active
                    && rec.window.holder_owner_id == subj
                    && rec.window.expires_at_tick > current_tick
                {
                    countdowns.push(TacticalWindowCountdownV1 {
                        kind: "pioneer_window".into(),
                        subject_id: rec.window.window_id.clone(),
                        remaining_ticks: rec.window.expires_at_tick - current_tick,
                    });
                }
            }
        }
    }

    project_shared_tactical_digest_v1(TacticalDigestProjectionInputV1 {
        world_id: query.world_id.to_string(),
        source_cut_tick: current_tick,
        since_tick: query.since_tick,
        is_authorized_owner_or_executor: query.is_authorized_owner_or_executor,
        prior_outcome_unknown_count: unknown_count,
        settled_triplets: triplets,
        pinned_dilemmas: dilemmas,
        fleet_status: snap.fleet_status,
        active_countdowns: countdowns,
        milestone_candidates: milestones,
    })
    .ok()
}

pub(crate) fn project_tactical_digest_from_world_state(
    state: &WorldState,
    query: &HostTacticalDigestQuery<'_>,
) -> Option<TacticalDigestV1> {
    let dc = state
        .module_states
        .get(KEY_DC)
        .and_then(|b| decode_module_blob::<VeteranDoctrineAndCorridorLedgerV1>(b));
    let mr = state
        .module_states
        .get(KEY_MR)
        .and_then(|b| decode_module_blob::<MeritReputationLedgerV1>(b));
    let fr = state
        .module_states
        .get(KEY_FR)
        .and_then(|b| decode_module_blob::<FrontierSurveyLedgerV1>(b));

    let spatial_reg = state
        .has_spatial_beacon_registry()
        .then(|| state.spatial_beacon_registry().ok())
        .flatten();
    let storms = storm_countdowns_from_spatial_registry(spatial_reg.as_ref(), state.time);

    let mut fleet = Vec::new();
    if let Some(subj) = query.subject_agent_id
        && let Some(ag) = state.agents.get(subj)
    {
        let power_level = storage_power_level_from_world_state(state, subj)
            .unwrap_or_else(|| ag.state.resources.get(ResourceKind::Electricity));
        fleet.push(TacticalFleetStatusSummaryV1 {
            agent_id: subj.to_string(),
            role_tag: active_doctrine_role_tag(dc.as_ref(), subj),
            durability_band: "healthy".into(),
            power_runway_band: derive_power_runway_band_label(
                power_level,
                query.idle_cost_per_tick,
            ),
        });
    }

    build_from_ledgers(
        TacticalLedgerSnapshot {
            dc: dc.as_ref(),
            mr: mr.as_ref(),
            fr: fr.as_ref(),
            current_tick: state.time,
            storm_countdowns: storms,
            fleet_status: fleet,
        },
        query,
    )
}

pub(crate) fn attach_tactical_digest_to_game_read_observation(
    agent_val: &mut Value,
    state_val: Option<&Value>,
    query: &HostTacticalDigestQuery<'_>,
) {
    if let Some(modules) = agent_val
        .get_mut("module_states")
        .and_then(Value::as_object_mut)
    {
        modules.remove(KEY_DC);
        modules.remove(KEY_MR);
    }
    let Some(st) = state_val else {
        return;
    };
    let Some(scope_agent) = query.subject_agent_id else {
        return;
    };
    let dc = decode_json_module_entry::<VeteranDoctrineAndCorridorLedgerV1>(st, KEY_DC);
    let mr = decode_json_module_entry::<MeritReputationLedgerV1>(st, KEY_MR);
    let fr = decode_json_module_entry::<FrontierSurveyLedgerV1>(st, KEY_FR);
    let tick = st.get("time").and_then(Value::as_u64).unwrap_or(0);

    let spatial_reg = decode_json_spatial_registry(st);
    let storms = storm_countdowns_from_spatial_registry(spatial_reg.as_ref(), tick);

    let power_level = storage_power_level_from_json_state(st, scope_agent).unwrap_or_else(|| {
        agent_val
            .pointer("/state/resources/amounts/electricity")
            .or_else(|| agent_val.pointer("/resources/amounts/electricity"))
            .and_then(Value::as_i64)
            .unwrap_or(0)
    });
    let fleet = vec![TacticalFleetStatusSummaryV1 {
        agent_id: scope_agent.to_string(),
        role_tag: active_doctrine_role_tag(dc.as_ref(), scope_agent),
        durability_band: "healthy".into(),
        power_runway_band: derive_power_runway_band_label(power_level, query.idle_cost_per_tick),
    }];

    if let Some(digest) = build_from_ledgers(
        TacticalLedgerSnapshot {
            dc: dc.as_ref(),
            mr: mr.as_ref(),
            fr: fr.as_ref(),
            current_tick: tick,
            storm_countdowns: storms,
            fleet_status: fleet,
        },
        query,
    ) && let Ok(val) = serde_json::to_value(digest)
        && let Some(obj) = agent_val.as_object_mut()
    {
        obj.insert("tactical_digest".to_string(), val);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_agent_api::spatial_beacon::{CrisisInstanceV2, SpatialCrisisAnchor};
    use oasis7_agent_api::world_geometry::ChunkCoord;
    use oasis7_world_gameplay_projection::tactical_digest_projection::validate_tactical_digest_wire_value_v1;
    use serde_json::json;

    #[test]
    fn disabled_mode_untouched_and_active_reads_spatial_storms_and_survival_runway() {
        let mut agent = json!({"id": "agent-a", "module_states": {KEY_DC: [1, 2, 3]}});
        let legacy_state = json!({"time": 50});
        let owner_q = HostTacticalDigestQuery {
            world_id: "world-1",
            subject_agent_id: Some("agent-a"),
            is_authorized_owner_or_executor: true,
            since_tick: 0,
            idle_cost_per_tick: 5,
        };
        attach_tactical_digest_to_game_read_observation(&mut agent, Some(&legacy_state), &owner_q);
        assert!(agent.get("tactical_digest").is_none());
        assert!(agent["module_states"].get(KEY_DC).is_none());

        let mut dc = VeteranDoctrineAndCorridorLedgerV1::new_active();
        for id in ["r1", "r2", "r3", "r4"] {
            dc.record_agent_milestone_receipt_v1(
                "agent-a",
                1,
                OperationalDoctrineKindV1::CorridorRelayAnchor,
                id,
            )
            .unwrap();
        }
        let mut mod_storm = CrisisRuleModifier::identity();
        mod_storm.power_attenuation_bps = 3_000;
        let crisis = CrisisInstanceV2::new_checked(
            "crisis-storm-7",
            "solar_storm",
            3,
            SpatialCrisisAnchor::Chunk(ChunkCoord { x: 0, y: 0, z: 0 }),
            100,
            10,
            115,
            160,
            mod_storm,
            120,
        )
        .unwrap();
        let mut sp_reg = SpatialBeaconRegistryV1::default();
        sp_reg
            .spatial_crises_v2
            .insert("crisis-storm-7".into(), crisis);
        let active_state = json!({
            "time": 120,
            "module_states": {
                KEY_DC: serde_json::to_vec(&dc).unwrap(),
                M4_SPATIAL_BEACON_STATE_KEY: serde_json::to_vec(&sp_reg).unwrap(),
            }
        });
        // 40 electricity at idle_cost_per_tick=5 => 8 survival ticks, delta=-5 => "deficit" (not "surplus")
        let mut owner_view =
            json!({"id": "agent-a", "state": {"resources": {"amounts": {"electricity": 40}}}});
        attach_tactical_digest_to_game_read_observation(
            &mut owner_view,
            Some(&active_state),
            &owner_q,
        );
        let parsed =
            validate_tactical_digest_wire_value_v1(&owner_view["tactical_digest"]).unwrap();
        assert_eq!(parsed.fleet_status[0].power_runway_band, "deficit");
        assert_eq!(parsed.active_countdowns[0].remaining_ticks, 40);
        assert!(
            parsed
                .next_milestone_preview
                .as_deref()
                .unwrap()
                .starts_with("80%:")
        );

        let mut stranger_view = json!({"id": "agent-a"});
        let stranger_q = HostTacticalDigestQuery {
            is_authorized_owner_or_executor: false,
            ..owner_q
        };
        attach_tactical_digest_to_game_read_observation(
            &mut stranger_view,
            Some(&active_state),
            &stranger_q,
        );
        let stranger =
            validate_tactical_digest_wire_value_v1(&stranger_view["tactical_digest"]).unwrap();
        assert!(stranger.fleet_status.is_empty());
        assert!(stranger.next_milestone_preview.is_none());
        assert_eq!(stranger.active_countdowns.len(), 1);

        use crate::game_read_api::parse_observation_since_tick_query;
        assert_eq!(parse_observation_since_tick_query(None), Ok(0));
        assert_eq!(
            parse_observation_since_tick_query(Some("since_tick=123")),
            Ok(123)
        );
        assert!(parse_observation_since_tick_query(Some("since_tick=abc")).is_err());
        assert!(parse_observation_since_tick_query(Some("since_tick=1&extra=2")).is_err());
    }
}
