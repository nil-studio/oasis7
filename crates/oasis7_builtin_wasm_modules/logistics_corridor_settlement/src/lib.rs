#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "logistics.corridor_settlement";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "tail",
            "quantity": 6,
            "due": 6,
            "unit_price": 5,
            "held": {
                "price": 5,
                "collateral": 2,
                "delivered": 5,
                "last": 6
            },
            "blocked": false,
            "confirmed_storms": 0
        }),
        json!({
            "kind": "close",
            "delivered": 5,
            "shortfall": 1,
            "completed_on_time": false,
            "paid": 25,
            "refund": 5,
            "released": 0,
            "compensated": 2,
            "disposition": "provider_shortfall_liquidated_compensation",
            "resolution_mode": "deterministic_corridor_auto"
        }),
    );
}
