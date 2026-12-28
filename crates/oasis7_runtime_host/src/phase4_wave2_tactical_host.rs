//! Host-side shared `<= 8,192 B` `TacticalDigestV1` adapter bridging `WorldState` and
//! `game_read_api` observation payloads through `oasis7_world_gameplay_projection` (`#11109`).

use oasis7_agent_api::phase4_veteran_corridor_reputation::{
    TacticalDigestV1, enforce_tactical_digest_budget_v1,
};
use oasis7_world_gameplay_projection::tactical_digest_projection::slice_tactical_digest_since_tick_v1;
use oasis7_world_state::merit_reputation_tracks::M4_PHASE4_MERIT_REPUTATION_STATE_KEY as KEY_MR;
use oasis7_world_state::phase4_wave2_tactical_digest::{
    WORLD_RULE_STATUS_TACTICAL_DIGEST_KEY_V1, WorldStateTacticalDigestQueryV1,
    project_tactical_digest_from_world_state_v1,
};
use oasis7_world_state::veteran_doctrine_and_corridor::M4_PHASE4_DOCTRINE_CORRIDOR_STATE_KEY as KEY_DC;
use serde_json::Value;

use crate::runtime::WorldState;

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
    if query.subject_agent_id.is_none() {
        return;
    }
    let resolved = rule_status
        .and_then(|s| s.get(WORLD_RULE_STATUS_TACTICAL_DIGEST_KEY_V1))
        .and_then(|v| serde_json::from_value::<TacticalDigestV1>(v.clone()).ok())
        .and_then(|d| finalize_preprojected_digest(d, query))
        .or_else(|| {
            let ws = serde_json::from_value::<WorldState>(state_val?.clone()).ok()?;
            project_tactical_digest_from_world_state(&ws, query)
        });
    if let Some(d) = resolved
        && let Ok(val) = serde_json::to_value(d)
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
        CrisisInstanceV2, CrisisRuleModifier, M4_SPATIAL_BEACON_STATE_KEY, SpatialBeaconRegistryV1,
        SpatialCrisisAnchor,
    };
    use oasis7_agent_api::world_action::{GeoPos, ResourceKind};
    use oasis7_agent_api::world_geometry::ChunkCoord;
    use oasis7_client_api::world_service_wire::AgentSignerDelegationChangeV1;
    use oasis7_world_gameplay_projection::tactical_digest_projection::validate_tactical_digest_wire_value_v1;
    use oasis7_world_state::veteran_doctrine_and_corridor::VeteranDoctrineAndCorridorLedgerV1;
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
        let anchor = SpatialCrisisAnchor::Chunk(ChunkCoord { x: 0, y: 0, z: 0 });
        let c = CrisisInstanceV2::new_checked(id, "solar_storm", 3, anchor, f, lead, s, e, m, now)
            .unwrap();
        let mut reg = SpatialBeaconRegistryV1::default();
        reg.spatial_crises_v2.insert(id.into(), c);
        reg
    }

    fn seed_dc(agent: &str) -> VeteranDoctrineAndCorridorLedgerV1 {
        let mut dc = VeteranDoctrineAndCorridorLedgerV1::new_active();
        for id in ["r1", "r2", "r3", "r4"] {
            dc.record_agent_milestone_receipt_v1(
                agent,
                1,
                OperationalDoctrineKindV1::CorridorRelayAnchor,
                id,
            )
            .unwrap();
        }
        dc
    }

    #[test]
    fn disabled_mode_untouched_and_active_reads_spatial_storms_and_survival_runway() {
        let mut base_world = oasis7_runtime::World::new();
        base_world.submit_action(oasis7_runtime::Action::RegisterAgent {
            agent_id: "agent-a".into(),
            pos: GeoPos::new(0, 0, 0),
        });
        base_world.step().unwrap();
        let mut agent = json!({"id": "agent-a", "module_states": {KEY_DC: [1, 2, 3]}});
        let oq = HostTacticalDigestQuery {
            world_id: "world-1",
            subject_agent_id: Some("agent-a"),
            is_authorized_owner_or_executor: true,
            since_tick: 0,
            idle_cost_per_tick: 5,
        };
        let disabled_st = serde_json::to_value(base_world.state()).unwrap();
        attach_tactical_digest_to_game_read_observation(&mut agent, Some(&disabled_st), None, &oq);
        assert!(
            agent.get("tactical_digest").is_none() && agent["module_states"].get(KEY_DC).is_none()
        );

        let mut active_st = disabled_st;
        active_st["time"] = json!(120);
        active_st["agents"]["agent-a"]["resources"]["electricity"] = json!(40);
        active_st["module_states"][KEY_DC] =
            json!(serde_json::to_vec(&seed_dc("agent-a")).unwrap());
        active_st["module_states"][M4_SPATIAL_BEACON_STATE_KEY] =
            json!(sample_storm("crisis-storm-7", 100, 10, 115, 160, 120).encode_bytes());
        let mut ws: WorldState = serde_json::from_value(active_st).unwrap();
        ws.agents
            .get_mut("agent-a")
            .unwrap()
            .state
            .resources
            .set(ResourceKind::Electricity, 40)
            .unwrap();
        let st = serde_json::to_value(&ws).unwrap();

        let mut ov = json!({"id": "agent-a"});
        attach_tactical_digest_to_game_read_observation(&mut ov, Some(&st), None, &oq);
        let parsed = validate_tactical_digest_wire_value_v1(&ov["tactical_digest"]).unwrap();
        assert_eq!(
            (
                parsed.fleet_status[0].power_runway_band.as_str(),
                parsed.active_countdowns[0].remaining_ticks
            ),
            ("deficit", 40)
        );
        assert!(
            parsed
                .next_milestone_preview
                .as_deref()
                .unwrap()
                .starts_with("80%:")
        );

        let mut sv = json!({"id": "agent-a"});
        let sq = HostTacticalDigestQuery {
            is_authorized_owner_or_executor: false,
            ..oq
        };
        attach_tactical_digest_to_game_read_observation(&mut sv, Some(&st), None, &sq);
        let stranger = validate_tactical_digest_wire_value_v1(&sv["tactical_digest"]).unwrap();
        assert!(
            stranger.fleet_status.is_empty()
                && stranger.next_milestone_preview.is_none()
                && stranger.active_countdowns.len() == 1
        );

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
        st_json["starter_oc_claims"]["7"] = json!({"agent_id": "7", "player_id": "owner", "public_key": pk7, "amount": 1, "claimed_at": 0});
        st_json["module_states"][KEY_DC] = json!(serde_json::to_vec(&seed_dc("7")).unwrap());
        st_json["module_states"][M4_SPATIAL_BEACON_STATE_KEY] =
            json!(sample_storm("storm-p1", 0, 1, 1, 50, 1).encode_bytes());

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
        let signed =
            oasis7_world_service::authority::sign_read_request("delegation", del, &sk7).unwrap();
        world.apply_agent_signer_delegation(&signed).unwrap();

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
            world_id: "read-world",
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
        assert!(owner_td.fleet_status.len() == 1 && owner_td.next_milestone_preview.is_some());
        let viewer_td = resolve_tactical_digest_from_state_or_rule_status(
            &owner_p.state,
            owner_p.world_rule_status.as_ref(),
            &oq,
        )
        .unwrap();
        assert_eq!(
            (viewer_td.fleet_status.len(), viewer_td.world_id.as_str()),
            (1, "read-world")
        );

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
        assert!(
            del_td.fleet_status.is_empty()
                && del_td.next_milestone_preview.is_none()
                && del_td.active_countdowns.len() == 1
        );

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
