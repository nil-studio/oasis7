#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "gameplay.spatial_crisis";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "register",
            "crisis_id": "rain-9",
            "crisis_kind": "rain",
            "edge_id": null,
            "window": {
                "forecast": 10,
                "from": 12,
                "until": 15
            },
            "min_lead_ticks": 0,
            "power_attenuation_bps": 10000,
            "now": 12
        }),
        json!({
            "kind": "read_registry",
            "min_lead_ticks": 1,
            "status": "active"
        }),
    );
}
