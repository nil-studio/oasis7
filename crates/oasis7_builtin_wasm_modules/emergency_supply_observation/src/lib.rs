#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "emergency.supply_observation";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "cover",
            "rows": [
                {
                    "beneficiary": "b",
                    "obligation": "a",
                    "balance": 6,
                    "normal": 7,
                    "electricity_per_interval": 4
                },
                {
                    "beneficiary": "b",
                    "obligation": "b",
                    "balance": 6,
                    "normal": 1,
                    "electricity_per_interval": 4
                }
            ]
        }),
        json!({
            "kind": "covered",
            "rows": [
                {
                    "coverage": 4,
                    "balance": 2,
                    "normal": 11
                },
                {
                    "coverage": 2,
                    "balance": 0,
                    "normal": 3
                }
            ]
        }),
    );
}
