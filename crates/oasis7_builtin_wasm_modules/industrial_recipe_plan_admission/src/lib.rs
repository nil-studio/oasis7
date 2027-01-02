#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.recipe_plan_admission";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "durability",
            "durability_ppm": 199999,
            "effective": {
                "kind": "effective",
                "slots": 2
            }
        }),
        json!({
            "kind": "read_jobs",
            "slots": 1
        }),
    );
}
