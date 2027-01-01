#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "emergency.supply_maintenance";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "refund",
            "provider_electricity": 3,
            "remaining": 7
        }),
        json!({
            "kind": "close",
            "electricity": 10,
            "active": false,
            "remaining": 0
        }),
    );
}
