use oasis7_agent_api::phase4_veteran_corridor_reputation::{
    MAX_TACTICAL_DIGEST_UTF8_BYTES, MAX_TACTICAL_DILEMMA_PINS, MAX_TACTICAL_TRIPLETS,
    TacticalDilemmaPinV1, TacticalFleetStatusSummaryV1, TacticalReportTripletV1,
    TacticalWindowCountdownV1,
};
use serde_json::json;

use super::*;

fn sample_input(is_owner: bool) -> TacticalDigestProjectionInputV1 {
    let active_countdowns = [
        ("pioneer_window", "chunk(1,0,0)", 95),
        ("storm_warning", "crisis-storm-3", 40),
    ]
    .into_iter()
    .map(|(k, s, r)| TacticalWindowCountdownV1 {
        kind: k.into(),
        subject_id: s.into(),
        remaining_ticks: r,
    })
    .collect();
    let milestone_candidates = [
        ("TooEarly", 5_000),
        ("CorridorRelayAnchor (4/5)", 8_000),
        ("AlreadyAlmostDone", 9_500),
    ]
    .into_iter()
    .map(|(l, p)| TacticalDigestMilestoneCandidateV1 {
        label: l.into(),
        progress_bps: p,
    })
    .collect();
    TacticalDigestProjectionInputV1 {
        world_id: "world-oasis".into(),
        source_cut_tick: 1_000,
        since_tick: 400,
        is_authorized_owner_or_executor: is_owner,
        prior_outcome_unknown_count: 1,
        settled_triplets: (0..5)
            .map(|i| TacticalReportTripletV1 {
                receipt_id: format!("rcpt-{i}"),
                settled_at_tick: 380 + i * 50,
                action_label: "corridor_checkpoint_delivery".into(),
                outcome_label: "settled_proportional".into(),
                impact_label: "+120 Data".into(),
            })
            .collect(),
        pinned_dilemmas: (0..3)
            .map(|i| TacticalDilemmaPinV1 {
                dilemma_id: format!("dil-{i}"),
                headline: format!("Buffer backpressure #{i}"),
                deadline_tick: Some(1_120 + i),
            })
            .collect(),
        fleet_status: vec![TacticalFleetStatusSummaryV1 {
            agent_id: "agent-0".into(),
            role_tag: "corridor_hauler".into(),
            durability_band: "healthy".into(),
            power_runway_band: "comfortable".into(),
        }],
        active_countdowns,
        milestone_candidates,
    }
}

#[test]
fn authorized_digest_sorts_caps_selects_70_to_90_pct_milestone_and_fits_8kib() {
    let digest = project_shared_tactical_digest_v1(sample_input(true)).unwrap();
    let raw = serde_json::to_value(&digest).unwrap();
    assert_eq!(
        validate_tactical_digest_wire_value_v1(&raw).unwrap(),
        digest
    );
    assert!(serde_json::to_vec(&digest).unwrap().len() <= MAX_TACTICAL_DIGEST_UTF8_BYTES);
    assert_eq!(digest.recent_triplets.len(), MAX_TACTICAL_TRIPLETS);
    assert_eq!(digest.recent_triplets[0].settled_at_tick, 580);
    assert_eq!(digest.pinned_dilemmas.len(), MAX_TACTICAL_DILEMMA_PINS);
    assert_eq!(digest.active_countdowns[0].kind, "storm_warning");
    assert_eq!(
        digest.next_milestone_preview.as_deref(),
        Some("80%: CorridorRelayAnchor (4/5)")
    );
    assert_eq!(
        slice_tactical_digest_since_tick_v1(digest, 500)
            .unwrap()
            .recent_triplets
            .len(),
        2
    );
}

#[test]
fn non_owner_digest_strips_private_fields_server_side_and_wire_validator_blocks_leaks() {
    let stranger = project_shared_tactical_digest_v1(sample_input(false)).unwrap();
    assert_eq!(stranger.prior_outcome_unknown_count, 0);
    assert!(stranger.recent_triplets.is_empty() && stranger.pinned_dilemmas.is_empty());
    assert!(stranger.fleet_status.is_empty() && stranger.next_milestone_preview.is_none());
    assert_eq!(stranger.active_countdowns.len(), 1);
    assert_eq!(stranger.active_countdowns[0].kind, "storm_warning");
    let mut leaked = serde_json::to_value(&stranger).unwrap();
    leaked["private_key"] = json!("deadbeef");
    assert!(validate_tactical_digest_wire_value_v1(&leaked).is_err());
}
