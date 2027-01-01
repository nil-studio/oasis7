#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.acquisition_merit";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "finish_pair",
            "forward": [
                0,
                140
            ],
            "reverse": [
                0,
                105
            ],
            "cycle_forward": 40,
            "cycle_reverse": 6,
            "threshold": 100
        }),
        json!({
            "kind": "pair",
            "forward": 100,
            "reverse": 99,
            "minimum": 99,
            "qualified": false
        }),
    );
}
