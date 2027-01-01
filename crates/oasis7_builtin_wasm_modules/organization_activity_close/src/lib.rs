#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "organization.activity_close";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "end_scan",
            "integrity": true,
            "now": 4,
            "close_cursor": 3,
            "started_at": 4,
            "pause": "gap"
        }),
        json!({
            "kind": "complete",
            "through": 4,
            "restart": 4
        }),
    );
}
