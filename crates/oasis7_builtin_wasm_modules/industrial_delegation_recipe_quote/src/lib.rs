#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.delegation_recipe_quote";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "compare",
            "submitted": {
                "batches": 6,
                "consume": 11,
                "produce": 12,
                "byproducts": 13,
                "power": 48,
                "ticks": 1,
                "reason": null
            },
            "base": {
                "batches": 6,
                "consume": 11,
                "produce": 12,
                "byproducts": 13,
                "power": 48,
                "ticks": 1,
                "reason": null
            },
            "world": {
                "batches": 6,
                "consume": 11,
                "produce": 12,
                "byproducts": 13,
                "power": 60,
                "ticks": 3,
                "reason": null
            },
            "preset": {
                "batches": 6,
                "consume": 11,
                "produce": 12,
                "byproducts": 13,
                "power": 60,
                "ticks": 3,
                "reason": null
            }
        }),
        json!({
            "kind": "domain_quote_plan_mismatch"
        }),
    );
}
