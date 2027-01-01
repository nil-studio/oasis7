#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.move_admission";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "scan",
            "purpose": {
                "kind": "movement",
                "from": {
                    "x_cm": 10,
                    "y_cm": 1,
                    "z_cm": 0
                },
                "has_rejection_cost": true
            },
            "to": {
                "x_cm": -5,
                "y_cm": 0,
                "z_cm": 12
            },
            "index": 0,
            "total": 1,
            "row": {
                "kind": "text",
                "value": "10:1:0"
            }
        }),
        json!({
            "kind": "move",
            "from": {
                "x_cm": 10,
                "y_cm": 1,
                "z_cm": 0
            },
            "to": {
                "x_cm": -5,
                "y_cm": 0,
                "z_cm": 12
            },
            "fee": "combined"
        }),
    );
}
