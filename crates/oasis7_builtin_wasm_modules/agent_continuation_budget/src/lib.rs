#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.continuation_budget";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "consume",
            "status": "pending",
            "remaining": 9,
            "spent": 3,
            "next_wake_tick": 4
        }),
        json!({
            "kind": "requeue",
            "enter_waking": true,
            "remaining": 6,
            "next_wake_tick": 4
        }),
    );
}
