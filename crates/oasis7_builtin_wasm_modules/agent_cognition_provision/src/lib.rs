#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.cognition_provision";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "grant",
            "binding": 42,
            "allowance": 107,
            "tick": 9
        }),
        json!({
            "kind": "stage_balance",
            "binding": 42,
            "available": 107,
            "reserved": 0,
            "issued_at_tick": 9
        }),
    );
}
