#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "gameplay.outcome_bounty";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "prepare_funding",
            "attempted": "0",
            "requested": "7",
            "liquid": "7",
            "restricted": "10",
            "held": "2"
        }),
        json!({
            "kind": "funding",
            "attempted": "0",
            "requested": "7",
            "liquid": "7",
            "restricted": "10",
            "held": "2"
        }),
    );
}
