#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "logistics.corridor_activation";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "funding",
            "price": [
                0,
                60
            ],
            "collateral": [
                0,
                24
            ],
            "operational": 3,
            "closure": 2,
            "receiver_data": 65,
            "provider_data": 24
        }),
        json!({
            "kind": "escrow",
            "receiver_debit": 65,
            "provider_debit": 24
        }),
    );
}
