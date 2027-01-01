#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "emergency.supply_request";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "counts",
            "requested": 4096,
            "controllers": 1024,
            "locations": 64
        }),
        json!({
            "kind": "read_service",
            "pass": "stage",
            "index": 0
        }),
    );
}
