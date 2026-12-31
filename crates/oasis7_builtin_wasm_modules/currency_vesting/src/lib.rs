#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "currency.vesting";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "current_epoch": 16,
            "start_epoch": 10,
            "cliff_epochs": 3,
            "linear_unlock_epochs": 4,
            "allocated_amount": "101",
            "claimed_amount": "10"
        }),
        json!({"kind": "quote", "unlocked": "75", "releasable": "65"}),
    );
}
