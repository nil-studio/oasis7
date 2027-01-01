#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "gameplay.checkpoint_window";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "resolve",
            "due": {
                "active": true,
                "declared": 7,
                "now": 9,
                "open": 9,
                "pending": 9
            },
            "prior": null,
            "required": 3,
            "pools": [
                {
                    "index": 4,
                    "streak": 2,
                    "attack": 16,
                    "defense": 0,
                    "upkeep": 12,
                    "threshold": 15
                }
            ]
        }),
        json!({
            "kind": "resolved",
            "outcome": "attacker_wins_control",
            "transfer": true,
            "edits": [
                {
                    "index": 5,
                    "streak": 3
                }
            ]
        }),
    );
}
