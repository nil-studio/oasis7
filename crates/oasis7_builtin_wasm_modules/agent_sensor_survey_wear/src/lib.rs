#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.sensor_survey_wear";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "slot",
            "operator": 7,
            "settled_at_tick": 31,
            "row": {
                "outer_key": 9,
                "item": "sensor_pack",
                "owner": 7,
                "status": "active",
                "remaining_service_units": 1
            }
        }),
        json!({
            "kind": "debit",
            "outer_key": 9,
            "remaining_service_units": 0,
            "retirement": {
                "retired_at_tick": 31,
                "reason": "sensor_pack_service_units_exhausted"
            }
        }),
    );
}
