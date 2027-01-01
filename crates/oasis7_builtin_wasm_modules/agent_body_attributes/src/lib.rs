#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.body_attributes";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "current": {
                "mass_kg": 100,
                "radius_cm": 100,
                "thrust_limit": 100,
                "cross_section_cm2": 100
            },
            "candidate": {
                "mass_kg": 100,
                "radius_cm": 100,
                "thrust_limit": 100,
                "cross_section_cm2": 9
            },
            "paid": 35
        }),
        json!({
            "kind": "rate_violation",
            "field": "cross_section_cm2",
            "previous": 100,
            "next": 9,
            "factor": 10
        }),
    );
}
