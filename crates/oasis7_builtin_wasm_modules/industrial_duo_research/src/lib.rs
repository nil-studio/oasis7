#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.duo_research";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "payer",
            "balance": [
                58710,
                456
            ]
        }),
        json!({
            "kind": "activated",
            "balance": [
                0,
                0
            ],
            "locked_operational": [
                25750,
                200
            ],
            "operational": {
                "transitions": 24,
                "balance": [
                    24720,
                    192
                ]
            },
            "closure": {
                "transitions": 32,
                "balance": [
                    32960,
                    256
                ]
            }
        }),
    );
}
