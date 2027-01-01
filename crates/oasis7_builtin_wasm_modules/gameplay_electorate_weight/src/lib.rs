#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "gameplay.electorate_weight";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "snapshot_tick": 5,
            "reputation_score": 22,
            "profile": {
                "stake_locked": 49,
                "warmup_until_tick": 5,
                "status": "active"
            }
        }),
        json!({
            "vote_weight_cap": 9
        }),
    );
}
