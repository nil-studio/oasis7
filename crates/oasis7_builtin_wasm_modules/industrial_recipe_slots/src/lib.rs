#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.recipe_slots";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "slot",
            "base": 1,
            "factory": 2,
            "row": {
                "rack": true,
                "active": true,
                "remaining": 1,
                "factory": 2
            }
        }),
        json!({
            "kind": "effective",
            "slots": 2
        }),
    );
}
