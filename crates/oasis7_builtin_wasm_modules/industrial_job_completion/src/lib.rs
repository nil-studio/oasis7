#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.job_completion";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "stack",
            "stream": "byproducts",
            "planned": null,
            "actual": null,
            "job": 8
        }),
        json!({
            "kind": "check_capacity",
            "exclude_job": 8
        }),
    );
}
