#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.production_followup";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "result",
            "lane": "paged",
            "original_id": 3,
            "before": {
                "active_jobs": 0,
                "status": "paused"
            },
            "event": {
                "kind": "recipe_started",
                "job_id": 3
            }
        }),
        json!({
            "kind": "resume",
            "job_id": 3,
            "history": "read_original_factory"
        }),
    );
}
