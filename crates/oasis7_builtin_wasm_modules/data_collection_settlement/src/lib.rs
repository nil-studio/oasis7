#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "data.collection_settlement";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "electricity": 8,
            "data": 7,
            "electricity_cost": 3,
            "data_amount": 4
        }),
        json!({
            "kind": "settled",
            "electricity": 5,
            "data": 11
        }),
    );
}
