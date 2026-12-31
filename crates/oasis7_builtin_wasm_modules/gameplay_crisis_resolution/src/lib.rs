#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "gameplay.crisis_resolution";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "now": 7,
            "success": false,
            "reads": [
                {
                    "resolver": true
                },
                {
                    "key": " c "
                },
                {
                    "crisis": {
                        "active": true,
                        "severity": 0,
                        "expires_at": 7
                    }
                },
                {
                    "strategy": " cool "
                }
            ]
        }),
        json!({
            "kind": "resolve",
            "crisis_id": "c",
            "strategy": "cool",
            "impact": -10
        }),
    );
}
