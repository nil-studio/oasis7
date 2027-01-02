#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.policy_settlement";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "settle",
            "last": {
                "request": 9,
                "disposition": "pending",
                "planned": 7
            },
            "request": 9,
            "active": true,
            "revision": 2,
            "reserved": 7,
            "settled": 5,
            "cap": 10,
            "tick": 12,
            "seq": 14,
            "outcome": {
                "kind": "applied",
                "receipt": 21,
                "delta": 6
            }
        }),
        json!({
            "kind": "settled_policy",
            "request": 9,
            "revision": 3,
            "reserved": 0,
            "settled": 11,
            "tick": 12,
            "seq": 14,
            "disposition": "applied",
            "receipt": 21,
            "reason": null,
            "status": "completed",
            "event": {
                "kind": "completed",
                "committed_progress": 11,
                "stop_cap": 10
            }
        }),
    );
}
