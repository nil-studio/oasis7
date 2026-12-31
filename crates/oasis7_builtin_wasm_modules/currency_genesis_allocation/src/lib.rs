#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "currency.genesis_allocation";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "plans": [
                {
                    "bucket_id": "z",
                    "ratio_bps": 5000,
                    "recipient": "owner",
                    "cliff_epochs": 0,
                    "linear_unlock_epochs": 0
                },
                {
                    "bucket_id": "b",
                    "ratio_bps": 2500,
                    "recipient": "owner",
                    "cliff_epochs": 0,
                    "linear_unlock_epochs": 0
                },
                {
                    "bucket_id": "a",
                    "ratio_bps": 2500,
                    "recipient": "owner",
                    "cliff_epochs": 0,
                    "linear_unlock_epochs": 0
                }
            ],
            "initial_supply": "11"
        }),
        json!({
            "kind": "allocate",
            "shares": [
                {
                    "index": 2,
                    "allocated_amount": "3"
                },
                {
                    "index": 1,
                    "allocated_amount": "2"
                },
                {
                    "index": 0,
                    "allocated_amount": "6"
                }
            ]
        }),
    );
}
