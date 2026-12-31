#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.safe_move_candidates";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "generation": 8,
            "instances_present": false,
            "active_present": false,
            "waypoints": [
                {
                    "x_cm": -1,
                    "y_cm": 0,
                    "z_cm": 3
                },
                {
                    "x_cm": -1,
                    "y_cm": 0,
                    "z_cm": 4
                }
            ],
            "forbidden": [
                true,
                false
            ]
        }),
        json!({
            "kind": "finish",
            "state": "awaiting_confirmation",
            "blocker": null,
            "candidates": [
                {
                    "candidate_id": "generation-8-endpoint-1",
                    "to": {
                        "x_cm": -1,
                        "y_cm": 0,
                        "z_cm": 4
                    },
                    "maximum_effects": 1,
                    "cost_upper_bound": 0
                }
            ]
        }),
    );
}
