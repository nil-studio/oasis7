#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "module.release_submission";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "roles_end",
            "next_id": 0,
            "unique_roles": 0
        }),
        json!({
            "kind": "submit",
            "request_id": 1,
            "defaults": [
                "security",
                "economy",
                "runtime"
            ]
        }),
    );
}
