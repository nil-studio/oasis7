#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "emergency.supply_review";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "reserved",
            "reserved": 17,
            "amount": 6
        }),
        json!({
            "kind": "cancelled",
            "reserved": 11,
            "allocation": 0,
            "decision": true
        }),
    );
}
