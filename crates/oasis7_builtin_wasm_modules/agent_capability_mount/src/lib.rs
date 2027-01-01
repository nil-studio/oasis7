#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.capability_mount";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "material",
            "item": "logistics_drone",
            "balance": 1
        }),
        json!({
            "kind": "prepare_transfer",
            "material": "logistics_drone",
            "sink_site": "__m4_commissioned_capability_sink__",
            "amount": 1,
            "distance_km": 0,
            "priority": "standard"
        }),
    );
}
