#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.mining_yield";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "scale",
            "nominal": 11,
            "key": "recipe.miner.extract_copper_ore",
            "fragment": "metal"
        }),
        json!({
            "kind": "amount",
            "amount": 15,
            "keep": true
        }),
    );
}
