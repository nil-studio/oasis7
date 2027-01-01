#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.job_start";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "authority",
            "binding": 4,
            "profile": 8,
            "now": 10,
            "row": {
                "binding": 4,
                "expires": 10,
                "profile": 8
            }
        }),
        json!({
            "kind": "next_parent"
        }),
    );
}
