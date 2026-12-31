#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "organization.successor";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "rank",
            "current": {
                "joined": 8,
                "submission_order": 3,
                "id": "alpha"
            },
            "best": {
                "joined": 8,
                "submission_order": 3,
                "id": "beta"
            }
        }),
        json!({
            "kind": "replace"
        }),
    );
}
