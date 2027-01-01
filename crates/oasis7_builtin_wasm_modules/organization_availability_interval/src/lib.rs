#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "organization.availability_interval";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "finalize_charged",
            "expected_from": 8,
            "through": 12,
            "event_binding": 2,
            "registration_binding": 2,
            "registration_receipt": 3,
            "target_last": {
                "evidence": "unknown",
                "through": 7,
                "binding": 2,
                "receipt": 3
            }
        }),
        json!({
            "kind": "extend",
            "through": 12,
            "pause": "availability_unknown"
        }),
    );
}
