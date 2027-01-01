#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.output_container";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "blocker",
            "key": 9,
            "planned": 3,
            "limit": null,
            "distinct": 4,
            "slots": 2
        }),
        json!({
            "kind": "full",
            "blocking_kind": 9,
            "current_output": 0,
            "in_flight_reserved_output": 0,
            "planned_output": 3,
            "capacity_limit": 0,
            "shortfall_capacity": 3,
            "distinct_slots_used": 4,
            "max_distinct_slots": 2,
            "slot_limit_exceeded": true
        }),
    );
}
