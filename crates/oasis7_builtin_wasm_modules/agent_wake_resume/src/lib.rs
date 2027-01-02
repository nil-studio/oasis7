#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.wake_resume";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "started",
            "request": [
                1,
                2,
                3,
                4,
                5
            ],
            "origin": [
                6,
                7,
                8,
                9
            ],
            "logical_tick": 9,
            "context_digest": 10
        }),
        json!({
            "kind": "append_context",
            "event_kind": "ContextCaptured",
            "request": [
                1,
                2,
                3,
                4,
                5
            ],
            "origin": [
                6,
                7,
                8,
                9
            ],
            "context_digest": 10,
            "logical_tick": 9,
            "status": "running"
        }),
    );
}
