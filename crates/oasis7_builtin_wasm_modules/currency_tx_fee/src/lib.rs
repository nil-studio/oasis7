#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "currency.tx_fee";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "base_fee": "18446744073709551617",
            "priority_tip": "3",
            "max_fee": "18446744073709551620",
            "gas_base_fee_burn_bps": 5000
        }),
        json!({
            "kind": "quoted",
            "required_fee": "18446744073709551620",
            "base_fee": "18446744073709551617",
            "priority_tip": "3",
            "burn_amount": "9223372036854775808",
            "treasury_amount": "9223372036854775812"
        }),
    );
}
