#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "power.order_matching";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "pair",
            "incoming": {
                "id": 9,
                "owner": 99,
                "side": "buy",
                "remaining": 15,
                "limit": 5
            },
            "resting": {
                "id": 8,
                "owner": 88,
                "side": "sell",
                "remaining": 10,
                "limit": 4
            }
        }),
        json!({
            "kind": "probe",
            "amount": 10,
            "seller": 88,
            "buyer": 99,
            "sell": 4,
            "buy": 5,
            "sell_id": 8,
            "buy_id": 9
        }),
    );
}
