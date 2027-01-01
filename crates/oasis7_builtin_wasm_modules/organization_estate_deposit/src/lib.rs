#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "organization.estate_deposit";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "manifest",
            "expected": 7,
            "current": 7,
            "count": 65535,
            "held_in_trust": true
        }),
        json!({
            "kind": "append_and_stable_sort_by_ref",
            "capacity": 65536,
            "version": 1,
            "held_in_trust": true,
            "disposed": false
        }),
    );
}
