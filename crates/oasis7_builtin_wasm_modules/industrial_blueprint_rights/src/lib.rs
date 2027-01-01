#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.blueprint_rights";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "quote",
            "bps": 1000,
            "electricity": 11,
            "electricity_floor": 3,
            "loss": 10,
            "loss_floor": 10,
            "input_mass": 15,
            "output_mass": 5
        }),
        json!({
            "kind": "discounted",
            "electricity": 10,
            "loss": 10,
            "bps": 1000
        }),
    );
}
