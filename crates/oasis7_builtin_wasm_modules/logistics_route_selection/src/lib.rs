#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "logistics.route_selection";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "compare",
            "candidate": {
                "distance_km": 100,
                "tariff": 300,
                "loss": 5,
                "hops": 2
            },
            "prior": {
                "distance_km": 101,
                "tariff": 0,
                "loss": 5,
                "hops": 1
            }
        }),
        json!({
            "kind": "replace"
        }),
    );
}
