use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["agent.spatial_observation", {
            "action": {
                "kind": "distance",
                "observer": [
                    0,
                    -1,
                    0
                ],
                "target": [
                    1,
                    0,
                    1
                ],
                "radius": 1
            },
            "expected": {
                "kind": "radius",
                "within": true
            }
        }],
        ["logistics.beacon_visibility", {
            "action": {
                "kind": "action",
                "projection": {
                    "kind": "visible",
                    "observer_colocated": false
                },
                "observer": 1,
                "maker": 2,
                "remaining_qty": 3,
                "revision": 5
            },
            "expected": {
                "kind": "fulfill",
                "taker_agent_ledger": 1,
                "expected_revision": 5,
                "fill_qty": 3,
                "disabled": true
            }
        }],
        ["gameplay.crisis_visibility", {
            "action": {
                "kind": "parts",
                "prior": 2,
                "balance": 3
            },
            "expected": {
                "kind": "total",
                "parts": 5
            }
        }],
        ["industrial.production_followup", {
            "action": {
                "kind": "result",
                "lane": "paged",
                "original_id": 3,
                "before": {
                    "active_jobs": 0,
                    "status": "paused"
                },
                "event": {
                    "kind": "recipe_started",
                    "job_id": 3
                }
            },
            "expected": {
                "kind": "resume",
                "job_id": 3,
                "history": "read_original_factory"
            }
        }]
    ])
}
