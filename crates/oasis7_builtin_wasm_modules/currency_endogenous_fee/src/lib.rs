#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "currency.endogenous_fee";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "fee_kind": "module_fee",
            "amount": "340282366920938463463374607431768211455",
            "gas_base_fee_burn_bps": 0,
            "slash_burn_bps": 0,
            "module_fee_burn_bps": 10000
        }),
        json!({
            "kind": "split",
            "burn_amount": "34028236692093846346337460743176821",
            "treasury_amount": "340248338684246369617028269971025034634"
        }),
    );
}
