#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "emergency.essential_consumption";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "power",
            "actor": 2,
            "quantity": 4,
            "row": {
                "beneficiary": 2,
                "remaining": 8
            },
            "latest": 4
        }),
        json!({
            "kind": "debit",
            "remaining": 0
        }),
    );
}
