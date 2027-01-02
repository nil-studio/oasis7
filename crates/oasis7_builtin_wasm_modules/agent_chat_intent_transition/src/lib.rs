#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.chat_intent_transition";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "replace",
            "current": {
                "id": 9,
                "status": "blocked"
            },
            "replaces": 9
        }),
        json!({
            "kind": "append",
            "supersede": 9,
            "stages": [
                "proposed",
                "submitted",
                "accepted"
            ]
        }),
    );
}
