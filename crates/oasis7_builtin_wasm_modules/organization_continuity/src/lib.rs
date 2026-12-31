#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "organization.continuity";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "dormancy",
            "clock": 43210,
            "observation_start": 10,
            "latest_activity": null
        }),
        json!("open_dormancy"),
    );
}
