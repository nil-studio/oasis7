#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "organization.case_open";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "current_clock",
            "origin": "voluntary_reorganization",
            "now": 5,
            "clock": 0
        }),
        json!({
            "kind": "prepare_open",
            "origin": "voluntary_reorganization",
            "policy_version": 1,
            "revision": 1,
            "phase": "awaiting_notice",
            "disposition": "none",
            "opened_at_world_tick": 5,
            "opened_at_clock": 0,
            "trigger": null
        }),
    );
}
