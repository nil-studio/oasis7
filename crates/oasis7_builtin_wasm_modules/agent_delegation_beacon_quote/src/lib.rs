#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.delegation_beacon_quote";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "slot",
            "requested_site": 2,
            "qty": 3,
            "row": {
                "site": 2,
                "status": "active",
                "remaining": 1,
                "currency": "electricity",
                "side": "sell_material",
                "unit_price": 5
            }
        }),
        json!({
            "kind": "quote",
            "units": 15
        }),
    );
}
