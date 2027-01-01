#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.wake_selection";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "rank",
            "tick": 10,
            "logical_tick": 9,
            "aging_after_ticks": 2,
            "agents": 3,
            "cursor": 1,
            "start": 4,
            "wakes": [
                {
                    "agent": 0,
                    "continuation": 3,
                    "next_wake_tick": 8,
                    "starvation_deadline_tick": 14,
                    "eligible_since_tick": 4,
                    "initial_priority": 0,
                    "wake_seq": 6
                }
            ]
        }),
        json!({
            "kind": "ranked",
            "logical_tick": 10,
            "next_start": 5,
            "keys": [
                [
                    1,
                    8,
                    4,
                    14,
                    1,
                    0,
                    3,
                    6,
                    4
                ]
            ]
        }),
    );
}
