#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.cognition_refund";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "close",
            "available": 55,
            "settled": 65,
            "prior_refund": 35,
            "amount": 20
        }),
        json!({
            "kind": "refunded",
            "available": 55,
            "consumed_amount": 65,
            "released_amount": 0,
            "refunded_amount": 20,
            "lease_refunded": 55,
            "net_amount": 45
        }),
    );
}
