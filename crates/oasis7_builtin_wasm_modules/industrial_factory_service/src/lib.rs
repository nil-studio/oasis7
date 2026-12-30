#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.factory_service";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "maintain",
            "requested": 7,
            "durability": 990000,
            "balances": [
                2,
                7
            ]
        }),
        json!({
            "kind": "repair",
            "ledger": "world",
            "parts": 1,
            "durability": 1000000
        }),
    );
}
