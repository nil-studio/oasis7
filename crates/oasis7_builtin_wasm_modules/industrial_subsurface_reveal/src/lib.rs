#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.subsurface_reveal";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "split",
            "amount": 6,
            "balance": 3,
            "reserved": 0,
            "extra": 0,
            "occupied": true,
            "distinct": 1,
            "slots": 1,
            "capacity": 5
        }),
        json!({
            "kind": "partition",
            "delivered": 2,
            "held": 4,
            "extra": 2,
            "occupy": false
        }),
    );
}
