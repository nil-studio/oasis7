#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.wake_revalidation";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "conditions_digest",
            "live": 6,
            "selected": 5
        }),
        json!({
            "kind": "terminate",
            "status": "rejected",
            "reason": "cognition_wake_evidence_stale"
        }),
    );
}
