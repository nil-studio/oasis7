#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "emergency.supply_authorization";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "reviewer",
            "reviewer": 8,
            "provider_controller": 9,
            "first": 700,
            "row": {
                "beneficiary": 8,
                "region": 2,
                "controller": 1,
                "registered": 100
            }
        }),
        json!({
            "kind": "debit_electricity",
            "reviewer_controller": 1
        }),
    );
}
