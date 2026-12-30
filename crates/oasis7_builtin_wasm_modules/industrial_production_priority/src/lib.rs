#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.production_priority";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "recipe",
            "recipe_id": "r",
            "outputs": [
                "x"
            ],
            "bottleneck_tags": [],
            "roles": [],
            "stocks": [],
            "balances": null
        }),
        json!({
            "kind": "read_role",
            "index": 0
        }),
    );
}
