#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "gameplay.crisis_visibility";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "parts",
            "prior": 2,
            "balance": 3
        }),
        json!({
            "kind": "total",
            "parts": 5
        }),
    );
}
