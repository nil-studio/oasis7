#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "organization.activity_settlement";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "receipt",
            "organization": 5,
            "key": 8,
            "now": 30,
            "present": false
        }),
        json!({
            "kind": "record",
            "organization": 5,
            "key": 8,
            "world_tick": 30,
            "external_atomic_exchange_settlement": true
        }),
    );
}
