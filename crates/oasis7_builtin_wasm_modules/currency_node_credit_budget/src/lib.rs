#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "currency.node_credit_budget";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "charge",
            "minted": 3,
            "budget": {
                "cap": 7,
                "allocated": 2,
                "remaining": 8
            }
        }),
        json!({
            "kind": "debit",
            "allocated": 5,
            "remaining": 5
        }),
    );
}
