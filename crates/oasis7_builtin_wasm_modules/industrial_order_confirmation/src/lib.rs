#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.order_confirmation";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "principal",
            "source_found": true,
            "quoted_at": 10
        }),
        json!({
            "kind": "hash_quote",
            "policy_version": 1,
            "recipe_id": "recipe.assembler.agent_mk1",
            "quoted_at": 10,
            "expires_at": 15,
            "inputs": [
                [
                    "alloy_plate",
                    8
                ],
                [
                    "control_chip",
                    4
                ],
                [
                    "module_rack",
                    1
                ],
                [
                    "motor_mk1",
                    4
                ],
                [
                    "sensor_pack",
                    2
                ]
            ],
            "electricity": 48
        }),
    );
}
