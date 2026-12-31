#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "logistics.beacon_trade";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "paid",
            "side": "buy_material",
            "remaining": 9,
            "locked": 63,
            "revision": 3,
            "qty": 4,
            "payment": 28
        }),
        json!({
            "kind": "filled",
            "remaining": 5,
            "locked": 35,
            "revision": 4,
            "closed": false
        }),
    );
}
