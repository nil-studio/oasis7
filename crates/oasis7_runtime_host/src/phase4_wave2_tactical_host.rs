//! Host-side shared `<= 8,192 B` `TacticalDigestV1` adapter bridging `WorldState` and
//! `game_read_api` observation payloads through `oasis7_world_gameplay_projection` (`#11109`).

use oasis7_agent_api::phase4_veteran_corridor_reputation::{
    MAX_TACTICAL_DILEMMA_PINS, TacticalDigestV1, enforce_tactical_digest_budget_v1,
};
use oasis7_world_gameplay_projection::tactical_digest_projection::slice_tactical_digest_since_tick_v1;
use oasis7_world_state::merit_reputation_tracks::M4_PHASE4_MERIT_REPUTATION_STATE_KEY as KEY_MR;
use oasis7_world_state::phase4_wave2_tactical_digest::{
    M4_PHASE4_CORRIDOR_CREDITED_TICKS_KEY as KEY_CRED, WORLD_RULE_STATUS_TACTICAL_DIGEST_KEY_V1,
    WorldStateTacticalDigestQueryV1, extract_dilemma_pins_and_unknown_count_v1,
    project_tactical_digest_from_world_state_v1,
};
use oasis7_world_state::veteran_doctrine_and_corridor::M4_PHASE4_DOCTRINE_CORRIDOR_STATE_KEY as KEY_DC;
use serde_json::Value;

use crate::runtime::WorldState;

pub(crate) type HostTacticalDigestQuery<'a> = WorldStateTacticalDigestQueryV1<'a>;

fn finalize_preprojected_digest(
    mut d: TacticalDigestV1,
    q: &HostTacticalDigestQuery<'_>,
) -> Option<TacticalDigestV1> {
    d.world_id = q.world_id.to_string();
    if !q.is_authorized_owner_or_executor {
        d.prior_outcome_unknown_count = 0;
        d.recent_triplets.clear();
        d.pinned_dilemmas.clear();
        d.fleet_status.clear();
        d.active_countdowns
            .retain(|c| c.remaining_ticks > 0 && c.kind == "storm_warning");
        d.next_milestone_preview = None;
        enforce_tactical_digest_budget_v1(&mut d).ok()?;
        d.since_tick = q.since_tick.min(d.source_cut_tick);
        return Some(d);
    }
    if let Some(subj) = q.subject_agent_id
        && (q.dilemma_inbox.is_some_and(|i| !i.cards.is_empty()) || !q.standing_policies.is_empty())
    {
        let (unk, pins) = extract_dilemma_pins_and_unknown_count_v1(
            subj,
            q.authoritative_owner_id.flatten(),
            matches!(q.authoritative_owner_id, Some(None)),
            q.dilemma_inbox,
            q.standing_policies,
            None,
            Vec::new(),
        );
        d.prior_outcome_unknown_count = d.prior_outcome_unknown_count.max(unk);
        for pin in pins {
            if !d
                .pinned_dilemmas
                .iter()
                .any(|p| p.dilemma_id == pin.dilemma_id)
            {
                let hi = pin.dilemma_id.ends_with(":prior_outcome_unknown")
                    || pin.dilemma_id.starts_with("doctrine_reconfirm:");
                if hi {
                    d.pinned_dilemmas.insert(0, pin);
                } else {
                    d.pinned_dilemmas.push(pin);
                }
            }
        }
        d.pinned_dilemmas.truncate(MAX_TACTICAL_DILEMMA_PINS);
    }
    slice_tactical_digest_since_tick_v1(d, q.since_tick).ok()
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
        .or_else(|| project_tactical_digest_from_world_state_v1(state, query))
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
        for k in [KEY_DC, KEY_MR, KEY_CRED] {
            m.remove(k);
        }
    }
    if query.subject_agent_id.is_none() {
        return;
    }
    let resolved = rule_status
        .and_then(|s| {
            serde_json::from_value::<TacticalDigestV1>(
                s.get(WORLD_RULE_STATUS_TACTICAL_DIGEST_KEY_V1)?.clone(),
            )
            .ok()
        })
        .and_then(|d| finalize_preprojected_digest(d, query))
        .or_else(|| {
            project_tactical_digest_from_world_state_v1(
                &serde_json::from_value::<WorldState>(state_val?.clone()).ok()?,
                query,
            )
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
    use crate::game_read_api::parse_observation_since_tick_query as pq;
    use ed25519_dalek::SigningKey;
    use oasis7_agent_api::phase4_duo_rd_and_frontier::{ChunkCoord3iV1, PioneerAllowedStepV1};
    use oasis7_agent_api::phase4_veteran_corridor_reputation::OperationalDoctrineKindV1;
    use oasis7_agent_api::spatial_beacon::{
        CrisisInstanceV2, CrisisRuleModifier, M4_SPATIAL_BEACON_STATE_KEY as KEY_SB,
        SpatialBeaconRegistryV1, SpatialCrisisAnchor,
    };
    use oasis7_agent_api::world_action::{GeoPos, ResourceKind};
    use oasis7_agent_api::world_geometry::ChunkCoord;
    use oasis7_client_api::world_service_wire::AgentSignerDelegationChangeV1;
    use oasis7_world_gameplay_projection::tactical_digest_projection::validate_tactical_digest_wire_value_v1 as check_td;
    use oasis7_world_state::frontier_survey_ledger::{
        FrontierSurveyLedgerV1, M4_PHASE4_FRONTIER_SURVEY_STATE_KEY as KEY_FR,
        SettleDeepSurveyInputV1,
    };
    use oasis7_world_state::veteran_doctrine_and_corridor::VeteranDoctrineAndCorridorLedgerV1;
    use serde_json::json;

    const UNK_LEDGER: &str = r#"{"grants":{},"spent":{},"decisions":{},"receipts":{},"controls":{"sp:state:pol1":{"record_kind":"standing_policy_v1","policy":{"schema_version":1,"world_id":"runtime-world","owner_id":"owner","agent_id":"7","policy_id":"pol-smelt","revision":1,"bound_grant_id":"g1","grant_source":"starter_claim:7:0","bound_grant_revision":1,"target_scope":{"object_id":"fac-1","allowed_action_kinds":["ScheduleRecipe"]},"stop_condition":{"kind":"completed_cycles","cap":4},"guardrails":{"electricity_floor":10,"max_batch_per_job":2,"max_transit_loss_bps":500,"min_durability_ppm":200000},"status":{"status":"active"},"settled_progress":0,"in_flight_reserved_progress":1,"last_submitted_request":{"request_id":"req-unk-77","request_digest":"d77","submitted_at_tick":1,"planned_delta":1,"disposition":{"state":"outcome_unknown"}},"created_at_tick":1,"updated_at_tick":1,"last_event_seq":9}}}}"#;

    fn pk_hex(b: u8) -> String {
        hex::encode(SigningKey::from_bytes(&[b; 32]).verifying_key().to_bytes())
    }
    fn mk_q<'a>(
        w: &'a str,
        ag: Option<&'a str>,
        own: Option<Option<&'a str>>,
        auth: bool,
    ) -> HostTacticalDigestQuery<'a> {
        HostTacticalDigestQuery {
            world_id: w,
            subject_agent_id: ag,
            authoritative_owner_id: own,
            is_authorized_owner_or_executor: auth,
            since_tick: 0,
            idle_cost_per_tick: 5,
            standing_policies: &[],
            dilemma_inbox: None,
        }
    }

    #[test]
    fn world_service_committed_projection_carries_audience_scoped_tactical_digest() {
        assert_eq!((pq(None), pq(Some("since_tick=123"))), (Ok(0), Ok(123)));
        assert!(pq(Some("since_tick=abc")).is_err() && pq(Some("since_tick=1&extra=2")).is_err());
        let (sk7, pk7, pk8) = (hex::encode([7_u8; 32]), pk_hex(7), pk_hex(8));
        let mut w = oasis7_runtime::World::new();
        w.submit_action(oasis7_runtime::Action::RegisterAgent {
            agent_id: "7".into(),
            pos: GeoPos::new(0, 0, 0),
        });
        w.step().unwrap();
        let mut dis_ag = json!({"id": "7", "module_states": {KEY_DC: [1, 2, 3]}});
        let dis_st = serde_json::to_value(w.state()).unwrap();
        attach_tactical_digest_to_game_read_observation(
            &mut dis_ag,
            Some(&dis_st),
            None,
            &mk_q("runtime-world", Some("7"), None, true),
        );
        assert!(
            dis_ag.get("tactical_digest").is_none()
                && dis_ag["module_states"].get(KEY_DC).is_none()
        );
        w.enable_phase4_wave2_doctrine_corridor_and_merit().unwrap();
        let mut st = w.state().clone();
        st.agents
            .get_mut("7")
            .unwrap()
            .state
            .resources
            .set(ResourceKind::Electricity, 40)
            .unwrap();
        let mut dc = VeteranDoctrineAndCorridorLedgerV1::new_active();
        for id in ["r1", "r2", "r3", "r4"] {
            dc.record_agent_milestone_receipt_v1(
                "7",
                1,
                OperationalDoctrineKindV1::CorridorRelayAnchor,
                id,
            )
            .unwrap();
        }
        let mut fr = FrontierSurveyLedgerV1::new_active(77, 1);
        let (c0, c1) = (ChunkCoord3iV1::new(0, 0, 0), ChunkCoord3iV1::new(1, 0, 0));
        fr.active_core_chunks.insert(c0);
        fr.admit_adjacent_frontier_chunk_v1(c1, c0, true).unwrap();
        fr.settle_deep_survey_and_issue_pioneer_window_v1(SettleDeepSurveyInputV1 {
            request_id: "ds-1".into(),
            chunk_coord: c1,
            explorer_owner_id: "owner".into(),
            has_valid_sensor_pack: true,
            allowed_step: PioneerAllowedStepV1::FirstExtractionBatch,
            settled_at_tick: 1,
            window_duration_ticks: 30,
        })
        .unwrap();
        let mut m = CrisisRuleModifier::identity();
        m.power_attenuation_bps = 3_000;
        let mut reg = SpatialBeaconRegistryV1::default();
        reg.spatial_crises_v2.insert(
            "storm-p1".into(),
            CrisisInstanceV2::new_checked(
                "storm-p1",
                "solar_storm",
                3,
                SpatialCrisisAnchor::Chunk(ChunkCoord { x: 0, y: 0, z: 0 }),
                0,
                1,
                1,
                50,
                m,
                1,
            )
            .unwrap(),
        );
        let mut st_j = serde_json::to_value(&st).unwrap();
        st_j["starter_oc_claims"]["7"] = json!({"agent_id": "7", "player_id": "owner", "public_key": pk7, "amount": 1, "claimed_at": 0});
        st_j["module_states"][KEY_DC] = json!(serde_json::to_vec(&dc).unwrap());
        st_j["module_states"][KEY_FR] = json!(serde_json::to_vec(&fr).unwrap());
        st_j["module_states"][KEY_SB] = json!(reg.encode_bytes());
        let w = oasis7_runtime::World::new_with_state(serde_json::from_value(st_j).unwrap());
        let mut snap = w.snapshot();
        snap.cognition["agent_delegation"] = serde_json::from_str(UNK_LEDGER).unwrap();
        let mut w = oasis7_runtime::World::from_snapshot(snap, w.journal().clone()).unwrap();
        w.bind_cognition_runtime("runtime-world", "main", 0, None, "pending", 0)
            .unwrap();
        w.install_capability_agent_identity("7", "owner", 1)
            .unwrap();
        let del: AgentSignerDelegationChangeV1 = serde_json::from_value(json!({
            "world_id":"runtime-world","branch_id":"main","agent_id":"7","owner_binding":"owner",
            "agent_identity_generation":1,"generation":1,"delegate_public_key":pk8,"revoked":false,"nonce":1
        })).unwrap();
        w.apply_agent_signer_delegation(
            &oasis7_world_service::authority::sign_read_request("delegation", del, &sk7).unwrap(),
        )
        .unwrap();
        let op =
            oasis7_world_service::projection::from_committed_world(&w, Some("7"), &pk7).unwrap();
        assert!(
            !op.state.module_states.contains_key(KEY_DC)
                && !op.state.module_states.contains_key(KEY_MR)
        );
        let oj = serde_json::to_value(&op).unwrap();
        let mut oag = oj["state"]["agents"]["7"].clone();
        let oq = mk_q("runtime-world", Some("7"), Some(Some("owner")), true);
        attach_tactical_digest_to_game_read_observation(
            &mut oag,
            oj.get("state"),
            oj.get("world_rule_status"),
            &oq,
        );
        let otd = check_td(&oag["tactical_digest"]).unwrap();
        assert_eq!(
            (
                otd.prior_outcome_unknown_count,
                otd.pinned_dilemmas[0].dilemma_id.as_str()
            ),
            (1, "dilemma:policy:pol-smelt:prior_outcome_unknown")
        );
        assert_eq!(otd.fleet_status[0].power_runway_band.as_str(), "deficit");
        assert!(
            otd.next_milestone_preview
                .as_deref()
                .unwrap()
                .starts_with("80%:")
        );
        assert!(
            otd.active_countdowns
                .iter()
                .any(|c| c.kind == "pioneer_window" && c.remaining_ticks == 30)
        );
        let vtd = resolve_tactical_digest_from_state_or_rule_status(
            &op.state,
            op.world_rule_status.as_ref(),
            &oq,
        )
        .unwrap();
        assert_eq!(
            (
                vtd.prior_outcome_unknown_count,
                vtd.active_countdowns.len(),
                vtd.world_id.as_str()
            ),
            (1, 2, "runtime-world")
        );
        let dp =
            oasis7_world_service::projection::from_committed_world(&w, Some("7"), &pk8).unwrap();
        let dj = serde_json::to_value(&dp).unwrap();
        let mut dag = dj["state"]["agents"]["7"].clone();
        attach_tactical_digest_to_game_read_observation(
            &mut dag,
            dj.get("state"),
            dj.get("world_rule_status"),
            &mk_q("runtime-world", Some("7"), None, false),
        );
        let dtd = check_td(&dag["tactical_digest"]).unwrap();
        assert!(
            dtd.prior_outcome_unknown_count == 0
                && dtd.pinned_dilemmas.is_empty()
                && dtd.fleet_status.is_empty()
                && dtd.next_milestone_preview.is_none()
                && dtd.active_countdowns.len() == 1
        );
        let pp = oasis7_world_service::projection::from_committed_world(&w, None, "").unwrap();
        let ptd = resolve_tactical_digest_from_state_or_rule_status(
            &pp.state,
            pp.world_rule_status.as_ref(),
            &mk_q("runtime-world", None, None, false),
        )
        .unwrap();
        assert!(ptd.fleet_status.is_empty() && ptd.active_countdowns.len() == 1);
    }
}
