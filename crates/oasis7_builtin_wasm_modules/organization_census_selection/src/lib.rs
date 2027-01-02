#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "organization.census_selection";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "clock",
            "latest": {
                "source": 9,
                "clock": 5
            },
            "source": 1,
            "clock": 5,
            "covered": true
        }),
        json!({
            "kind": "next_activity",
            "latest": {
                "source": 1,
                "clock": 5
            }
        }),
    );
}
