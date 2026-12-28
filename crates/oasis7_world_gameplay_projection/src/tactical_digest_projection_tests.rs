use oasis7_agent_api::phase4_veteran_corridor_reputation::{
    TacticalDigestV1, TacticalReportTripletV1,
};
use serde_json::json;

use super::*;

#[test]
fn cursor_slicing_filters_triplets_and_wire_validator_blocks_forbidden_keys() {
    let digest = TacticalDigestV1 {
        world_id: "world-oasis".into(),
        source_cut_tick: 600,
        since_tick: 0,
        prior_outcome_unknown_count: 1,
        recent_triplets: [380, 520, 580]
            .into_iter()
            .map(|t| TacticalReportTripletV1 {
                receipt_id: format!("rcpt-{t}"),
                settled_at_tick: t,
                action_label: "corridor_cp".into(),
                outcome_label: "delivered".into(),
                impact_label: "+20 Data".into(),
            })
            .collect(),
        pinned_dilemmas: Vec::new(),
        fleet_status: Vec::new(),
        active_countdowns: Vec::new(),
        next_milestone_preview: Some("80%: CorridorRelayAnchor (4/5)".into()),
        truncated: false,
    };
    let sliced = slice_tactical_digest_since_tick_v1(digest, 500).unwrap();
    assert_eq!(sliced.recent_triplets.len(), 2);
    let mut raw = serde_json::to_value(&sliced).unwrap();
    assert_eq!(
        validate_tactical_digest_wire_value_v1(&raw).unwrap(),
        sliced
    );
    raw["private_key"] = json!("deadbeef");
    assert!(validate_tactical_digest_wire_value_v1(&raw).is_err());
}
