use std::collections::BTreeSet;

use oasis7_agent_api::phase4_duo_rd_and_frontier::{
    BeltAnomalyKindV1, ChunkCoord3iV1, FrontierSurveyErrorV1, PioneerAllowedStepV1,
    derive_belt_survey_site_v1,
};

use crate::WorldState;
use oasis7_world_state::frontier_survey_ledger::{
    FrontierSurveyLedgerV1, M4_PHASE4_FRONTIER_SURVEY_STATE_KEY, SettleDeepSurveyInputV1,
    TransferPioneerWindowInputV1, world_phase4_frontier_survey_rule_mode,
};

#[test]
fn default_world_state_keeps_frontier_survey_mode_disabled() {
    let ws = WorldState::default();
    assert!(!world_phase4_frontier_survey_rule_mode(&ws).is_active());
}

#[test]
fn frontier_survey_enforces_6_adjacency_json_roundtrip_and_single_non_extending_transfer() {
    let mut kinds = BTreeSet::new();
    for x in 1..=32 {
        kinds.insert(
            derive_belt_survey_site_v1(99, ChunkCoord3iV1::new(x, 0, 0), 1).hidden_anomaly_kind,
        );
    }
    assert_eq!(
        kinds.len(),
        4,
        "seed derivation must cover all 4 BeltAnomalyKindV1 variants: {kinds:?}"
    );
    assert!(kinds.contains(&BeltAnomalyKindV1::HighRadiationRarePocket));

    let mut ledger = FrontierSurveyLedgerV1::new_active(99, 1);
    let origin = ChunkCoord3iV1::new(0, 0, 0);
    ledger.active_core_chunks.insert(origin);

    assert_eq!(
        ledger.admit_adjacent_frontier_chunk_v1(ChunkCoord3iV1::new(1, 1, 0), origin, true),
        Err(FrontierSurveyErrorV1::NonAdjacentLeapfrogRejected)
    );
    assert_eq!(
        ledger.admit_adjacent_frontier_chunk_v1(ChunkCoord3iV1::new(2, 0, 0), origin, true),
        Err(FrontierSurveyErrorV1::NonAdjacentLeapfrogRejected)
    );
    assert_eq!(
        ledger.admit_adjacent_frontier_chunk_v1(ChunkCoord3iV1::new(1, 0, 0), origin, false),
        Err(FrontierSurveyErrorV1::LogisticsOrCommsLinkMissing)
    );

    let frontier = ChunkCoord3iV1::new(1, 0, 0);
    let site = ledger
        .admit_adjacent_frontier_chunk_v1(frontier, origin, true)
        .expect("6-face-adjacent frontier admitted");
    assert!(!site.deep_survey_settled);

    assert_eq!(
        ledger.settle_deep_survey_and_issue_pioneer_window_v1(SettleDeepSurveyInputV1 {
            request_id: "srv-no-pack".to_string(),
            chunk_coord: frontier,
            explorer_owner_id: "owner-scout".to_string(),
            has_valid_sensor_pack: false,
            allowed_step: PioneerAllowedStepV1::MicroDepotAnchor,
            settled_at_tick: 500,
            window_duration_ticks: 180,
        }),
        Err(FrontierSurveyErrorV1::SensorPackRequired)
    );

    let win = ledger
        .settle_deep_survey_and_issue_pioneer_window_v1(SettleDeepSurveyInputV1 {
            request_id: "srv-1".to_string(),
            chunk_coord: frontier,
            explorer_owner_id: "owner-scout".to_string(),
            has_valid_sensor_pack: true,
            allowed_step: PioneerAllowedStepV1::MicroDepotAnchor,
            settled_at_tick: 500,
            window_duration_ticks: 180,
        })
        .expect("first deep survey issues pioneer window");
    assert_eq!(win.expires_at_tick, 680);
    assert_eq!(win.transfer_remaining, 1);

    let raw_json = serde_json::to_vec(&ledger).expect("populated frontier ledger JSON serialize");
    let decoded: FrontierSurveyLedgerV1 =
        serde_json::from_slice(&raw_json).expect("populated frontier ledger JSON deserialize");
    assert_eq!(decoded, ledger);
    let mut ws = WorldState::default();
    ws.module_states
        .insert(M4_PHASE4_FRONTIER_SURVEY_STATE_KEY.to_string(), raw_json);
    assert!(world_phase4_frontier_survey_rule_mode(&ws).is_active());

    let xferred = ledger
        .transfer_pioneer_window_v1(TransferPioneerWindowInputV1 {
            request_id: "pw-xfer-1".to_string(),
            chunk_coord: frontier,
            current_holder_owner_id: "owner-scout".to_string(),
            recipient_owner_id: "owner-builder".to_string(),
            recipient_adjacent_logistics_and_step_eligible: true,
            current_tick: 560,
        })
        .expect("single transfer succeeds");
    assert_eq!(xferred.holder_owner_id, "owner-builder");
    assert_eq!(xferred.transfer_remaining, 0);
    assert_eq!(xferred.expires_at_tick, 680);

    assert_eq!(
        ledger.transfer_pioneer_window_v1(TransferPioneerWindowInputV1 {
            request_id: "pw-xfer-2".to_string(),
            chunk_coord: frontier,
            current_holder_owner_id: "owner-builder".to_string(),
            recipient_owner_id: "owner-third".to_string(),
            recipient_adjacent_logistics_and_step_eligible: true,
            current_tick: 570,
        }),
        Err(FrontierSurveyErrorV1::TransferLimitExhausted)
    );

    let consumed = ledger
        .consume_pioneer_window_v1(
            "pw-consume-1",
            frontier,
            "owner-builder",
            PioneerAllowedStepV1::MicroDepotAnchor,
            600,
        )
        .expect("single-step consume");
    assert!(!consumed.tenure_or_sovereignty_granted);
    assert!(consumed.public_baseline_published);
    assert_eq!(
        ledger.consume_pioneer_window_v1(
            "pw-consume-2",
            frontier,
            "owner-builder",
            PioneerAllowedStepV1::MicroDepotAnchor,
            605,
        ),
        Err(FrontierSurveyErrorV1::PioneerWindowNotActive)
    );
}
