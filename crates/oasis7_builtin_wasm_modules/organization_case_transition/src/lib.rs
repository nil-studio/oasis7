#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "organization.case_transition";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "end_notice",
            "revision": 8,
            "clock": 10081,
            "notified": 1,
            "latest": null
        }),
        json!({
            "kind": "advance",
            "phase": "protection",
            "revision": 9,
            "start": 10081,
            "window": 43201,
            "end": 53281,
            "resume": null
        }),
    );
}
