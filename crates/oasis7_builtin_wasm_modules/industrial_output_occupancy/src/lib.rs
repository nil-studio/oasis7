#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.output_occupancy";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "measure",
            "tally": {
                "used": 0,
                "pressure": false
            },
            "spec": true,
            "settled": 10,
            "in_flight": 2,
            "held": null,
            "limit": 12
        }),
        json!({
            "kind": "compare",
            "settled": 10,
            "projection": {
                "tally": {
                    "used": 1,
                    "pressure": true
                },
                "amounts": {
                    "settled_amount": 10,
                    "in_flight_reserved_amount": 2,
                    "buffer_held_amount": 0,
                    "committed_total": 12,
                    "capacity_limit": 12,
                    "remaining_capacity": 0,
                    "saturated": true
                }
            }
        }),
    );
}
