use oasis7_agent_api::phase4_veteran_corridor_reputation::TacticalDigestV1;
use serde_json::json;

use super::*;

#[test]
fn cursor_slicing_filters_triplets_and_wire_validator_blocks_forbidden_keys() {
    let digest: TacticalDigestV1 = serde_json::from_str(r#"{"world_id":"world-oasis","source_cut_tick":600,"since_tick":0,"prior_outcome_unknown_count":1,"recent_triplets":[{"receipt_id":"rcpt-380","settled_at_tick":380,"action_label":"corridor_cp","outcome_label":"delivered","impact_label":"+20 Data"},{"receipt_id":"rcpt-520","settled_at_tick":520,"action_label":"corridor_cp","outcome_label":"delivered","impact_label":"+20 Data"},{"receipt_id":"rcpt-580","settled_at_tick":580,"action_label":"corridor_cp","outcome_label":"delivered","impact_label":"+20 Data"}],"pinned_dilemmas":[],"fleet_status":[],"active_countdowns":[],"next_milestone_preview":"80%: CorridorRelayAnchor (4/5)","truncated":false}"#).unwrap();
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
