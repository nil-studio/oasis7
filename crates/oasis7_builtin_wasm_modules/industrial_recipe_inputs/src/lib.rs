#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.recipe_inputs";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "order": "canonical",
            "consume": [
                {
                    "kind": "z",
                    "amount": 5
                }
            ],
            "produce": [
                {
                    "kind": "x",
                    "amount": 2
                }
            ],
            "profiles": [
                [
                    {
                        "kind": "a",
                        "amount": 2
                    },
                    {
                        "kind": "z",
                        "amount": 1
                    }
                ]
            ]
        }),
        json!({
            "kind": "inputs",
            "stacks": [
                {
                    "kind": "a",
                    "amount": 4
                },
                {
                    "kind": "z",
                    "amount": 7
                }
            ]
        }),
    );
}
