#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.micro_depot";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "slot",
            "site": 3,
            "pass": {
                "kind": "select"
            },
            "row": {
                "outer_key": 7,
                "item": "factory_core",
                "active": true,
                "units": 2,
                "target_site": 3
            }
        }),
        json!({
            "kind": "retire",
            "outer_key": 7,
            "units": 0
        }),
    );
}
