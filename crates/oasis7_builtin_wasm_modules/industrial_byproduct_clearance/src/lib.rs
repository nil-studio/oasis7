#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.byproduct_clearance";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "quote",
            "electricity": 4,
            "stock": 7,
            "amount": 5,
            "tail": "",
            "chunk": " steel_scrap ",
            "last": true
        }),
        json!({
            "kind": "check_scope",
            "quote": {
                "requested_amount": 5,
                "available_amount": 7,
                "electricity_before": 4,
                "electricity_cost": 3
            }
        }),
    );
}
