#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "starter.slot_admission";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "canonical",
            "pinned": {
                "factory_id": "f",
                "tier": 2,
                "recipe_slots": 1,
                "tags": [
                    " B ",
                    "a",
                    "",
                    "b"
                ]
            },
            "spec": {
                "factory_id": "f",
                "tier": 2,
                "recipe_slots": 1,
                "tags": [
                    "a",
                    "b"
                ]
            }
        }),
        json!("read_power"),
    );
}
