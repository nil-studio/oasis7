#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.order_progress";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "progress_eligibility",
            "eligible": true,
            "completed_work_ticks": 11,
            "blocked_at": 13,
            "last_progress_tick": 24,
            "now": 25
        }),
        json!({
            "kind": "work",
            "phase": "awaiting_delivery",
            "completed_work_ticks": 12,
            "last_progress_tick": 25,
            "ready_at": 25,
            "produced_at": 25
        }),
    );
}
