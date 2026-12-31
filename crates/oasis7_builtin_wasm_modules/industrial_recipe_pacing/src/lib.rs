#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.recipe_pacing";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "schedule",
            "context": {
                "recipe": "recipe.smelter.iron_ingot",
                "batches": 6,
                "durability_ppm": 499999,
                "tags": {
                    "quantum": null,
                    "surcharge_bps": null,
                    "ladder": false
                }
            },
            "plan": {
                "power": 60,
                "ticks": 3
            },
            "catalog": {
                "base": {
                    "power": 48,
                    "ticks": 1
                },
                "same_shape": true
            },
            "from_module_resolution": false,
            "is_emergency_power": false
        }),
        json!({
            "kind": "priced",
            "terms": {
                "power": 60,
                "ticks": 3
            }
        }),
    );
}
