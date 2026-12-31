#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "power.redemption";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "redeem_credits": 7,
            "credits_per_power_unit": 3,
            "min_redeem_power_unit": 1,
            "max_redeem_power_per_epoch": 5,
            "redeemed_power_units": 1
        }),
        json!({
            "kind": "quote",
            "granted_power_units": 2
        }),
    );
}
