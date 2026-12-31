use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["power.generation_settlement", {
            "action": {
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
            },
            "expected": {
                "kind": "attenuate",
                "gross": 24,
                "pending": {
                    "before": 4,
                    "fuel_after": 2
                }
            }
        }],
        ["agent.safe_move_candidates", {
            "action": {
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
            },
            "expected": {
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
            }
        }],
        ["module.release_review", {
            "action": {
                "kind": "approve",
                "request_id": 9,
                "status": "approved",
                "role": " QA Ä "
            },
            "expected": {
                "kind": "check_binding",
                "role": "qa Ä"
            }
        }]
    ])
}
