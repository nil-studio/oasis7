#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "market.matching";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "ask": 5,
            "bidder_is_seller": false,
            "same_currency": true,
            "offer": 7,
            "order": 1,
            "leader": "none",
            "balance": {
                "available": 5
            }
        }),
        json!({
            "replace": {
                "price": 5
            }
        }),
    );
}
