#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.cognition_lease_close";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "close",
            "op": "settle",
            "reserved_amount": 100,
            "consumed_amount": 65,
            "prior_settled": 0,
            "available": 35,
            "reserved": 0
        }),
        json!({
            "kind": "closed",
            "operation": "settle",
            "status": "settled",
            "reserved_amount": 100,
            "settled_amount": 65,
            "consumed_amount": 65,
            "released_amount": 0,
            "refunded_amount": 35,
            "compensated_amount": 0,
            "net_amount": 65,
            "reason": null,
            "available": 35,
            "reserved": 0
        }),
    );
}
