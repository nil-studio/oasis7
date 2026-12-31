#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "starter.package_quote";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "input_batches": 16,
            "reads": [
                {
                    "kind": "factory",
                    "build_cost": [
                        {
                            "kind": "ore",
                            "amount": 2
                        },
                        {
                            "kind": "ore",
                            "amount": 3
                        },
                        {
                            "kind": " ",
                            "amount": 1
                        }
                    ]
                },
                {
                    "kind": "recipe",
                    "power_required": 7
                },
                {
                    "kind": "maintenance",
                    "stacks": [
                        {
                            "kind": "oil",
                            "amount": 1
                        },
                        {
                            "kind": "ore",
                            "amount": 4
                        }
                    ]
                }
            ]
        }),
        json!({
            "kind": "quote",
            "materials": {
                " ": 1,
                "oil": 16,
                "ore": 69
            },
            "electricity": 112
        }),
    );
}
