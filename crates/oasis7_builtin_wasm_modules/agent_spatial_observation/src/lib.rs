#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.spatial_observation";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "distance",
            "observer": [
                0,
                -1,
                0
            ],
            "target": [
                1,
                0,
                1
            ],
            "radius": 1
        }),
        json!({
            "kind": "radius",
            "within": true
        }),
    );
}
