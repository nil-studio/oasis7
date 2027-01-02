#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "logistics.beacon_visibility";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "action",
            "projection": {
                "kind": "visible",
                "observer_colocated": false
            },
            "observer": 1,
            "maker": 2,
            "remaining_qty": 3,
            "revision": 5
        }),
        json!({
            "kind": "fulfill",
            "taker_agent_ledger": 1,
            "expected_revision": 5,
            "fill_qty": 3,
            "disabled": true
        }),
    );
}
