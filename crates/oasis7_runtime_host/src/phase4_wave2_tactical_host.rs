//! Host-side shared `<= 8,192 B` `TacticalDigestV1` adapter bridging `WorldState` and
//! `game_read_api` observation payloads through `oasis7_world_gameplay_projection` (`#11109`).

use std::collections::BTreeMap;

use oasis7_agent_api::phase4_veteran_corridor_reputation::{
    TacticalDigestV1, TacticalFleetStatusSummaryV1, enforce_tactical_digest_budget_v1,
};
use oasis7_agent_api::spatial_beacon::{M4_SPATIAL_BEACON_STATE_KEY, SpatialBeaconRegistryV1};
use oasis7_world_gameplay_projection::tactical_digest_projection::slice_tactical_digest_since_tick_v1;
use oasis7_world_state::frontier_survey_ledger::{
    FrontierSurveyLedgerV1, M4_PHASE4_FRONTIER_SURVEY_STATE_KEY as KEY_FR,
};
use oasis7_world_state::merit_reputation_tracks::{
    M4_PHASE4_MERIT_REPUTATION_STATE_KEY as KEY_MR, MeritReputationLedgerV1,
};
use oasis7_world_state::phase4_wave2_tactical_digest::{
    WORLD_RULE_STATUS_TACTICAL_DIGEST_KEY_V1, WorldStateTacticalDigestQueryV1,
    active_doctrine_role_tag_v1, derive_power_runway_band_label_v1,
    project_tactical_digest_from_ledgers_v1, project_tactical_digest_from_world_state_v1,
    storm_countdowns_from_spatial_registry_v1,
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

impl<'a> HostTacticalDigestQuery<'a> {
    fn as_ws_query(&self) -> WorldStateTacticalDigestQueryV1<'a> {
        WorldStateTacticalDigestQueryV1 {
            world_id: self.world_id,
            subject_agent_id: self.subject_agent_id,
            is_authorized_owner_or_executor: self.is_authorized_owner_or_executor,
            since_tick: self.since_tick,
            idle_cost_per_tick: self.idle_cost_per_tick,
        }
    }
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

fn extract_json_module_bytes(st: &Value, key: &str) -> Option<Vec<u8>> {
    st.get("module_states")?
        .get(key)?
        .as_array()?
        .iter()
        .map(|v| v.as_u64().and_then(|n| u8::try_from(n).ok()))
        .collect()
}

fn decode_json_module_entry<T: DeserializeOwned>(st: &Value, key: &str) -> Option<T> {
    if let Some(b) = extract_json_module_bytes(st, key)
        && let Ok(v) = serde_json::from_slice::<T>(&b)
    {
        return Some(v);
    }
    serde_json::from_value::<T>(st.get("module_states")?.get(key)?.clone()).ok()
}

fn decode_json_spatial_registry(st: &Value) -> Option<SpatialBeaconRegistryV1> {
    if let Some(b) = extract_json_module_bytes(st, M4_SPATIAL_BEACON_STATE_KEY)
        && let Ok(reg) = SpatialBeaconRegistryV1::decode_bytes(&b)
    {
        return Some(reg);
    }
    let raw = st.get("module_states")?.get(M4_SPATIAL_BEACON_STATE_KEY)?;
    serde_json::from_value::<SpatialBeaconRegistryV1>(raw.clone()).ok()
}

fn storage_power_level_from_json_state(st: &Value, agent_id: &str) -> Option<i64> {
    let modules = st.get("module_states")?.as_object()?;
    let mut keys: Vec<&str> = st
        .get("module_instances")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(_, i)| {
            i.get("active").and_then(Value::as_bool) == Some(true)
                && i.get("module_id").and_then(Value::as_str) == Some(M1_STORAGE_POWER_MODULE_ID)
        })
        .map(|(id, _)| id.as_str())
        .collect();
    if keys.is_empty() && modules.contains_key(M1_STORAGE_POWER_MODULE_ID) {
        keys.push(M1_STORAGE_POWER_MODULE_ID);
    }
    keys.sort_unstable();
    for key in keys {
        let parsed = if let Some(b) = extract_json_module_bytes(st, key) {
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

fn finalize_preprojected_digest(
    mut d: TacticalDigestV1,
    query: &HostTacticalDigestQuery<'_>,
) -> Option<TacticalDigestV1> {
    d.world_id = query.world_id.to_string();
    if !query.is_authorized_owner_or_executor {
        d.prior_outcome_unknown_count = 0;
        d.recent_triplets.clear();
        d.pinned_dilemmas.clear();
        d.fleet_status.clear();
        d.active_countdowns
            .retain(|c| c.remaining_ticks > 0 && c.kind == "storm_warning");
        d.next_milestone_preview = None;
        enforce_tactical_digest_budget_v1(&mut d).ok()?;
        d.since_tick = query.since_tick.min(d.source_cut_tick);
        return Some(d);
    }
    slice_tactical_digest_since_tick_v1(d, query.since_tick).ok()
}

pub(crate) fn project_tactical_digest_from_world_state(
    state: &WorldState,
    query: &HostTacticalDigestQuery<'_>,
) -> Option<TacticalDigestV1> {
    project_tactical_digest_from_world_state_v1(state, &query.as_ws_query())
}

pub(crate) fn resolve_tactical_digest_from_state_or_rule_status(
    state: &WorldState,
    rule_status: Option<&Value>,
    query: &HostTacticalDigestQuery<'_>,
) -> Option<TacticalDigestV1> {
    rule_status
        .and_then(|s| s.get(WORLD_RULE_STATUS_TACTICAL_DIGEST_KEY_V1))
        .and_then(|v| serde_json::from_value::<TacticalDigestV1>(v.clone()).ok())
        .and_then(|d| finalize_preprojected_digest(d, query))
        .or_else(|| project_tactical_digest_from_world_state(state, query))
}

pub(crate) fn attach_tactical_digest_to_game_read_observation(
    agent_val: &mut Value,
    state_val: Option<&Value>,
    rule_status: Option<&Value>,
    query: &HostTacticalDigestQuery<'_>,
) {
    if let Some(m) = agent_val
        .get_mut("module_states")
        .and_then(Value::as_object_mut)
    {
        m.remove(KEY_DC);
        m.remove(KEY_MR);
    }
    let Some(scope_agent) = query.subject_agent_id else {
        return;
    };
    if let Some(d) = rule_status
        .and_then(|s| s.get(WORLD_RULE_STATUS_TACTICAL_DIGEST_KEY_V1))
        .and_then(|v| serde_json::from_value::<TacticalDigestV1>(v.clone()).ok())
        .and_then(|d| finalize_preprojected_digest(d, query))
    {
        if let Ok(val) = serde_json::to_value(d)
            && let Some(obj) = agent_val.as_object_mut()
        {
            obj.insert("tactical_digest".into(), val);
        }
        return;
    }
    let Some(st) = state_val else { return };
    let dc = decode_json_module_entry::<VeteranDoctrineAndCorridorLedgerV1>(st, KEY_DC);
    let mr = decode_json_module_entry::<MeritReputationLedgerV1>(st, KEY_MR);
    let fr = decode_json_module_entry::<FrontierSurveyLedgerV1>(st, KEY_FR);
    let tick = st.get("time").and_then(Value::as_u64).unwrap_or(0);
    let storms =
        storm_countdowns_from_spatial_registry_v1(decode_json_spatial_registry(st).as_ref(), tick);
    let power_level = storage_power_level_from_json_state(st, scope_agent).unwrap_or_else(|| {
        agent_val
            .pointer("/state/resources/amounts/electricity")
            .or_else(|| agent_val.pointer("/resources/amounts/electricity"))
            .and_then(Value::as_i64)
            .unwrap_or(0)
    });
    let fleet = vec![TacticalFleetStatusSummaryV1 {
        agent_id: scope_agent.into(),
        role_tag: active_doctrine_role_tag_v1(dc.as_ref(), scope_agent),
        durability_band: "healthy".into(),
        power_runway_band: derive_power_runway_band_label_v1(power_level, query.idle_cost_per_tick),
    }];
    if let Some(d) = project_tactical_digest_from_ledgers_v1(
        dc.as_ref(),
        mr.as_ref(),
        fr.as_ref(),
        tick,
        storms,
        fleet,
        &query.as_ws_query(),
    ) && let Ok(val) = serde_json::to_value(d)
        && let Some(obj) = agent_val.as_object_mut()
    {
        obj.insert("tactical_digest".into(), val);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::SigningKey;
    use oasis7_agent_api::phase4_veteran_corridor_reputation::OperationalDoctrineKindV1;
    use oasis7_agent_api::spatial_beacon::{
        CrisisInstanceV2, CrisisRuleModifier, SpatialCrisisAnchor,
    };
    use oasis7_agent_api::world_action::GeoPos;
    use oasis7_agent_api::world_geometry::ChunkCoord;
    use oasis7_client_api::world_service_wire::AgentSignerDelegationChangeV1;
    use oasis7_world_gameplay_projection::tactical_digest_projection::validate_tactical_digest_wire_value_v1;
    use serde_json::json;

    fn sample_storm(
        id: &str,
        f: u64,
        lead: u64,
        s: u64,
        e: u64,
        now: u64,
    ) -> SpatialBeaconRegistryV1 {
        let mut m = CrisisRuleModifier::identity();
        m.power_attenuation_bps = 3_000;
        let c = CrisisInstanceV2::new_checked(
            id,
            "solar_storm",
            3,
            SpatialCrisisAnchor::Chunk(ChunkCoord { x: 0, y: 0, z: 0 }),
            f,
            lead,
            s,
            e,
            m,
            now,
        )
        .unwrap();
        let mut reg = SpatialBeaconRegistryV1::default();
        reg.spatial_crises_v2.insert(id.into(), c);
        reg
    }

    #[test]
    fn disabled_mode_untouched_and_active_reads_spatial_storms_and_survival_runway() {
        let mut agent = json!({"id": "agent-a", "module_states": {KEY_DC: [1, 2, 3]}});
        let owner_q = HostTacticalDigestQuery {
            world_id: "world-1",
            subject_agent_id: Some("agent-a"),
            is_authorized_owner_or_executor: true,
            since_tick: 0,
            idle_cost_per_tick: 5,
        };
        attach_tactical_digest_to_game_read_observation(
            &mut agent,
            Some(&json!({"time": 50})),
            None,
            &owner_q,
        );
        assert!(
            agent.get("tactical_digest").is_none() && agent["module_states"].get(KEY_DC).is_none()
        );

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
        let sp = sample_storm("crisis-storm-7", 100, 10, 115, 160, 120);
        let active_st = json!({
            "time": 120,
            "module_states": {
                KEY_DC: serde_json::to_vec(&dc).unwrap(),
                M4_SPATIAL_BEACON_STATE_KEY: serde_json::to_vec(&sp).unwrap(),
            }
        });
        let mut owner_v =
            json!({"id": "agent-a", "state": {"resources": {"amounts": {"electricity": 40}}}});
        attach_tactical_digest_to_game_read_observation(
            &mut owner_v,
            Some(&active_st),
            None,
            &owner_q,
        );
        let parsed = validate_tactical_digest_wire_value_v1(&owner_v["tactical_digest"]).unwrap();
        assert_eq!(parsed.fleet_status[0].power_runway_band, "deficit");
        assert_eq!(parsed.active_countdowns[0].remaining_ticks, 40);
        assert!(
            parsed
                .next_milestone_preview
                .as_deref()
                .unwrap()
                .starts_with("80%:")
        );

        let mut stranger_v = json!({"id": "agent-a"});
        let stranger_q = HostTacticalDigestQuery {
            is_authorized_owner_or_executor: false,
            ..owner_q
        };
        attach_tactical_digest_to_game_read_observation(
            &mut stranger_v,
            Some(&active_st),
            None,
            &stranger_q,
        );
        let stranger =
            validate_tactical_digest_wire_value_v1(&stranger_v["tactical_digest"]).unwrap();
        assert!(stranger.fleet_status.is_empty() && stranger.next_milestone_preview.is_none());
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

    #[test]
    fn world_service_committed_projection_carries_audience_scoped_tactical_digest() {
        let sk7 = hex::encode([7_u8; 32]);
        let pk7 = hex::encode(
            SigningKey::from_bytes(&[7_u8; 32])
                .verifying_key()
                .to_bytes(),
        );
        let pk8 = hex::encode(
            SigningKey::from_bytes(&[8_u8; 32])
                .verifying_key()
                .to_bytes(),
        );

        let mut world = oasis7_runtime::World::new();
        world.submit_action(oasis7_runtime::Action::RegisterAgent {
            agent_id: "7".into(),
            pos: GeoPos::new(0, 0, 0),
        });
        world.step().unwrap();
        world
            .enable_phase4_wave2_doctrine_corridor_and_merit()
            .unwrap();

        let mut st_json = serde_json::to_value(world.state()).unwrap();
        st_json["starter_oc_claims"]["7"] = json!({
            "agent_id": "7", "player_id": "owner", "public_key": pk7, "amount": 1, "claimed_at": 0,
        });
        let mut dc = VeteranDoctrineAndCorridorLedgerV1::new_active();
        for id in ["m1", "m2", "m3", "m4"] {
            dc.record_agent_milestone_receipt_v1(
                "7",
                1,
                OperationalDoctrineKindV1::CorridorRelayAnchor,
                id,
            )
            .unwrap();
        }
        st_json["module_states"][KEY_DC] = json!(serde_json::to_vec(&dc).unwrap());
        st_json["module_states"][M4_SPATIAL_BEACON_STATE_KEY] = json!(
            sample_storm("storm-p1", 0, 1, 1, 50, 1)
                .encode_bytes()
                .unwrap()
        );

        let mut world =
            oasis7_runtime::World::new_with_state(serde_json::from_value(st_json).unwrap());
        world
            .bind_cognition_runtime("read-world", "main", 0, None, "pending", 0)
            .unwrap();
        world
            .install_capability_agent_identity("7", "owner", 1)
            .unwrap();
        let del = AgentSignerDelegationChangeV1 {
            world_id: "read-world".into(),
            branch_id: "main".into(),
            agent_id: "7".into(),
            owner_binding: "owner".into(),
            agent_identity_generation: 1,
            generation: 1,
            delegate_public_key: pk8.clone(),
            revoked: false,
            nonce: 1,
        };
        world
            .apply_agent_signer_delegation(
                &oasis7_world_service::authority::sign_read_request("delegation", del, &sk7)
                    .unwrap(),
            )
            .unwrap();

        let owner_p =
            oasis7_world_service::projection::from_committed_world(&world, Some("7"), &pk7)
                .unwrap();
        assert!(
            !owner_p.state.module_states.contains_key(KEY_DC)
                && !owner_p.state.module_states.contains_key(KEY_MR)
        );
        let owner_j = serde_json::to_value(&owner_p).unwrap();
        let mut owner_ag = owner_j["state"]["agents"]["7"].clone();
        let oq = HostTacticalDigestQuery {
            world_id: "live",
            subject_agent_id: Some("7"),
            is_authorized_owner_or_executor: true,
            since_tick: 0,
            idle_cost_per_tick: 5,
        };
        attach_tactical_digest_to_game_read_observation(
            &mut owner_ag,
            owner_j.get("state"),
            owner_j.get("world_rule_status"),
            &oq,
        );
        let owner_td =
            validate_tactical_digest_wire_value_v1(&owner_ag["tactical_digest"]).unwrap();
        assert_eq!(owner_td.fleet_status.len(), 1);
        assert!(owner_td.next_milestone_preview.is_some());
        let viewer_td = resolve_tactical_digest_from_state_or_rule_status(
            &owner_p.state,
            owner_p.world_rule_status.as_ref(),
            &oq,
        )
        .unwrap();
        assert_eq!(viewer_td.fleet_status.len(), 1);

        let del_p = oasis7_world_service::projection::from_committed_world(&world, Some("7"), &pk8)
            .unwrap();
        let del_j = serde_json::to_value(&del_p).unwrap();
        let mut del_ag = del_j["state"]["agents"]["7"].clone();
        let dq = HostTacticalDigestQuery {
            is_authorized_owner_or_executor: false,
            ..oq
        };
        attach_tactical_digest_to_game_read_observation(
            &mut del_ag,
            del_j.get("state"),
            del_j.get("world_rule_status"),
            &dq,
        );
        let del_td = validate_tactical_digest_wire_value_v1(&del_ag["tactical_digest"]).unwrap();
        assert!(del_td.fleet_status.is_empty() && del_td.next_milestone_preview.is_none());
        assert_eq!(del_td.active_countdowns.len(), 1);

        let pub_p =
            oasis7_world_service::projection::from_committed_world(&world, None, "").unwrap();
        let pub_q = HostTacticalDigestQuery {
            subject_agent_id: None,
            ..dq
        };
        let pub_td = resolve_tactical_digest_from_state_or_rule_status(
            &pub_p.state,
            pub_p.world_rule_status.as_ref(),
            &pub_q,
        )
        .unwrap();
        assert!(pub_td.fleet_status.is_empty() && pub_td.active_countdowns.len() == 1);
    }
}
