#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "organization.case_visibility";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "entry",
            "field": "remedy",
            "authorized": false
        }),
        json!({
            "kind": "redact",
            "clear": [
                "fact_ref",
                "evidence_refs",
                "supported_scope_refs"
            ],
            "null": "adjudication_ref",
            "zero": null
        }),
    );
}
