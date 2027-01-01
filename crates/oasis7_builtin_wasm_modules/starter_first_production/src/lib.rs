#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "starter.first_production";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "scale",
            "amount": 8,
            "published": 2,
            "accepted": 3
        }),
        json!({
            "kind": "set_expected",
            "amount": 12
        }),
    );
}
