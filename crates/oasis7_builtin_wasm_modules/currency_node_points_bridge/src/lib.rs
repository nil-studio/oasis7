#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "currency.node_points_bridge";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "budget": "9",
            "settlements": [
                {
                    "node_id": "a",
                    "awarded_points": 1
                },
                {
                    "node_id": "z",
                    "awarded_points": 4
                },
                {
                    "node_id": "ignored",
                    "awarded_points": 0
                }
            ]
        }),
        json!({
            "kind": "allocate",
            "total": "9",
            "shares": [
                {
                    "node_id": "a",
                    "amount": "1"
                },
                {
                    "node_id": "z",
                    "amount": "8"
                }
            ]
        }),
    );
}
