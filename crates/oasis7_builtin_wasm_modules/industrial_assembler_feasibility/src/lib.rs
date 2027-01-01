#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.assembler_feasibility";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "history",
            "now": 19,
            "receipt": true,
            "last_recipe": "recipe.smelter.iron_ingot",
            "completed_jobs": 1,
            "has_snapshot": true
        }),
        json!({
            "kind": "read_snapshot",
            "receipt": true
        }),
    );
}
