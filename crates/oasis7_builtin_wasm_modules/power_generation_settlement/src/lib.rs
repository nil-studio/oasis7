#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "power.generation_settlement";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "plan",
            "plant": "thermal",
            "path": "spatial",
            "reason": "depreciation_tick",
            "current_ppm": 10,
            "previous_ppm": 10,
            "next_ppm": 9,
            "status": "idle",
            "fuel_available": 3,
            "owner_electricity": 4
        }),
        json!({
            "kind": "attenuate",
            "gross": 24,
            "pending": {
                "before": 4,
                "fuel_after": 2
            }
        }),
    );
}
