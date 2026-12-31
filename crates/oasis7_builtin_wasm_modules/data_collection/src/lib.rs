#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "data.collection";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "electricity_cost": 8,
            "data_amount": 1,
            "reads": [
                {
                    "collector": true
                },
                {
                    "unbuilt_lease": false
                },
                {
                    "electricity": 7
                }
            ]
        }),
        json!({
            "kind": "insufficient",
            "requested": 8,
            "available": 7
        }),
    );
}
