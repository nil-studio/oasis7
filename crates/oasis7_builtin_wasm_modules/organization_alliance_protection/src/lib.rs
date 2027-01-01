#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "organization.alliance_protection";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "legacy",
            "scan": "event",
            "subject": "dissolve",
            "id": 1,
            "row": {
                "organization": 1,
                "phase": "notice",
                "disposition": "none"
            }
        }),
        json!({
            "kind": "next_legacy",
            "scan": "event"
        }),
    );
}
