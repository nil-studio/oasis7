#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "logistics.beacon_release";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "expire",
            "escrow": {
                "side": "buy_material",
                "settlement_currency": "main_token_oc",
                "locked_escrow_balance": 9,
                "revision": 3
            }
        }),
        json!({
            "kind": "release",
            "transfer": "main_token_oc",
            "released_escrow_balance": 9,
            "previous_revision": 3,
            "new_revision": 4,
            "remaining_qty": 0,
            "locked_escrow_balance": 0,
            "terminal_status": "expired"
        }),
    );
}
