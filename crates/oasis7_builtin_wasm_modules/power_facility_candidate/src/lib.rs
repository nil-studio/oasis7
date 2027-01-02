#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "power.facility_candidate";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "progression",
            "built": false,
            "in_flight": true,
            "result": {
                "kind": "block_legacy"
            }
        }),
        json!({
            "kind": "occupied",
            "unlocked": false
        }),
    );
}
