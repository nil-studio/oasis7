#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "emergency.supply_delivery";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "settle",
            "quantity": 2,
            "allocation": 3,
            "remaining": 7,
            "reserved": 5,
            "fulfilled": 1,
            "power": {
                "remaining": 4,
                "delivered": 8
            }
        }),
        json!({
            "kind": "prepare_delivery",
            "create_power": false,
            "power_remaining": 6,
            "delivered": 10,
            "reserved": 3,
            "fulfilled": 3,
            "remaining": 5,
            "allocation": 1
        }),
    );
}
