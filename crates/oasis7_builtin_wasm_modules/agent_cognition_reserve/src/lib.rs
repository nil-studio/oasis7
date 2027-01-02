#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.cognition_reserve";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "reserve",
            "available": 0,
            "reserved": 7,
            "amount": 100
        }),
        json!({
            "kind": "reserved",
            "status": "reserved",
            "operation": "reserve",
            "available": 0,
            "reserved": 107,
            "reserved_amount": 100,
            "settled_amount": 0,
            "consumed_amount": 0,
            "released_amount": 0,
            "refunded_amount": 0,
            "compensated_amount": 0,
            "net_amount": 0
        }),
    );
}
