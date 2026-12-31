#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.release_profile_admission";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "products": 0,
            "recipes": 1,
            "factories": 0,
            "reads": [
                {
                    "kind": "checked",
                    "family": "recipe",
                    "id": "r"
                },
                {
                    "kind": "present",
                    "family": "recipe",
                    "id": "r",
                    "exists": true
                }
            ]
        }),
        json!({
            "kind": "overwrite",
            "family": "recipe",
            "id": "r"
        }),
    );
}
