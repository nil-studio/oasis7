#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "gameplay.meta_progress";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "apply",
            "track": "work",
            "points": 81,
            "achievement": "tier.work.gold",
            "track_points": 19,
            "total_points": 20,
            "tiers": null,
            "achievements": []
        }),
        json!({
            "kind": "updated",
            "track_points": 100,
            "total_points": 101,
            "tiers": [
                "bronze",
                "gold",
                "silver"
            ],
            "achievements": [
                "tier.work.bronze",
                "tier.work.gold",
                "tier.work.silver"
            ]
        }),
    );
}
