#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "logistics.legacy_supply_recovery";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "settle",
            "input": 9,
            "delivered": 6,
            "line": {
                "reserved": 9,
                "fulfilled": 3
            }
        }),
        json!({
            "kind": "stage_settlement",
            "reserved": 0,
            "fulfilled": 9,
            "settled": true
        }),
    );
}
