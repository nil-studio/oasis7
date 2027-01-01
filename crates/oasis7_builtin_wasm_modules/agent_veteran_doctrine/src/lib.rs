#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.veteran_doctrine";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "override",
            "op": "mute",
            "card": {
                "state": "active",
                "pinned": true
            }
        }),
        json!({
            "kind": "check_override_deck",
            "state": "muted",
            "pinned": false,
            "freeze_on_success": true
        }),
    );
}
