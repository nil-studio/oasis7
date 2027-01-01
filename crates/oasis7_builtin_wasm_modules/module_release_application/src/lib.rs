#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "module.release_application";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "request",
            "path": "hot",
            "status": "partially_approved"
        }),
        json!({
            "kind": "check_freeze"
        }),
    );
}
