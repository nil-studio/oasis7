#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "emergency.supply_allocation";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "available": 3,
            "needs": [
                {
                    "need_id": "b",
                    "interval_start": 1,
                    "public_critical": true,
                    "controller_id": "b",
                    "obligation_id": "b",
                    "demand": 2
                },
                {
                    "need_id": "a",
                    "interval_start": 1,
                    "public_critical": true,
                    "controller_id": "a",
                    "obligation_id": "a",
                    "demand": 2
                }
            ]
        }),
        json!({
            "kind": "allocate",
            "amounts": {
                "a": 2,
                "b": 1
            }
        }),
    );
}
