#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "emergency.supply_freeze";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "demand",
            "snapshot": 2,
            "normal": 2,
            "minimum": 9,
            "fulfilled": 1,
            "reserved": 3,
            "location": 1,
            "provider_location": 1
        }),
        json!({
            "kind": "include",
            "remaining": 3
        }),
    );
}
