#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "organization.membership_history";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "finish",
            "view": {
                "present": true,
                "open": false,
                "found": false
            },
            "subject": "join",
            "now": 5,
            "event_ref": 11
        }),
        json!({
            "kind": "join",
            "joined": 5,
            "event_ref": 11
        }),
    );
}
