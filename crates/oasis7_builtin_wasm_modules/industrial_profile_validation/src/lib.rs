#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.profile_validation";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "factory",
            "profile": {
                "factory_id": "mill",
                "tier": 2,
                "recipe_slots": 3,
                "tags": [
                    "b",
                    "a"
                ]
            },
            "existing": {
                "factory_id": "mill",
                "tier": 2,
                "recipe_slots": 3,
                "tags": [
                    "a",
                    "b"
                ]
            }
        }),
        json!({
            "kind": "factory_conflict"
        }),
    );
}
