#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.continuation_admission";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "prepare",
            "now": 9,
            "wake_seq": 1,
            "next_wake_tick": 12,
            "max_starvation_ticks": 6,
            "initial_priority": 0
        }),
        json!({
            "kind": "enqueue",
            "next_wake_tick": 12,
            "eligible_since_tick": 9,
            "starvation_deadline_tick": 15,
            "initial_priority": 0,
            "wake_seq": 1,
            "retry_seq": 0,
            "status": "pending",
            "pending_reason": "capacity_available"
        }),
    );
}
