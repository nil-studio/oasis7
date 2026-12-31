#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "gameplay.threat_risk";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "war",
            "active": true,
            "intensity": 3
        }),
        json!({
            "kind": "war",
            "entries": [
                {
                    "target": "aggressor_alliance_id",
                    "prefix": "alliance:",
                    "score": 30
                },
                {
                    "target": "defender_alliance_id",
                    "prefix": "alliance:",
                    "score": 30
                },
                {
                    "target": "global",
                    "prefix": "global:war",
                    "score": 30
                }
            ]
        }),
    );
}
