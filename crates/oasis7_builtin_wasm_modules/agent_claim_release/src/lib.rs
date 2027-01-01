#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.claim_release";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "request",
            "claimer": 1,
            "target": 8,
            "epoch": 4,
            "row": {
                "claim": {
                    "target": 8,
                    "owner": 1,
                    "release_requested_at_epoch": null
                },
                "release_cooldown_epochs": 3
            }
        }),
        json!({
            "kind": "prepare_request",
            "claimer": 1,
            "target": 8,
            "write_key": 8,
            "requested_at_epoch": 4,
            "ready_at_epoch": 7
        }),
    );
}
