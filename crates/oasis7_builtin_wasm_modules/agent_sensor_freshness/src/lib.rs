#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.sensor_freshness";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "finish",
            "count": 2,
            "assessed_tick": 10,
            "base_ttl_ticks": 12,
            "now": 47
        }),
        json!({
            "kind": "freshness",
            "assessed_tick": 10,
            "base_ttl_ticks": 12,
            "sensor_bonus_ttl_ticks": 24,
            "fresh_until_tick": 46,
            "is_fresh_at_current_tick": false,
            "active_sensor_pack_slots": 2,
            "hazard_forecast_eligible": true
        }),
    );
}
