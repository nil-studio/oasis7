use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["logistics.drone_service", {
            "action": {
                "kind": "slot",
                "slot": {
                    "outer_key": 7,
                    "item": "logistics_drone",
                    "active": true,
                    "units": 1,
                    "owner": 1,
                    "target": {
                        "kind": "agent",
                        "id": 1
                    }
                },
                "requester": 1,
                "source": {
                    "kind": "world"
                },
                "legacy": null,
                "probe": {
                    "kind": "start"
                },
                "wear": true
            },
            "expected": {
                "kind": "debit",
                "outer_key": 7,
                "remaining": 0,
                "retired": true
            }
        }],
        ["industrial.order_progress", {
            "action": {
                "kind": "progress_eligibility",
                "eligible": true,
                "completed_work_ticks": 11,
                "blocked_at": 13,
                "last_progress_tick": 24,
                "now": 25
            },
            "expected": {
                "kind": "work",
                "phase": "awaiting_delivery",
                "completed_work_ticks": 12,
                "last_progress_tick": 25,
                "ready_at": 25,
                "produced_at": 25
            }
        }],
        ["industrial.job_completion", {
            "action": {
                "kind": "stack",
                "stream": "byproducts",
                "planned": null,
                "actual": null,
                "job": 8
            },
            "expected": {
                "kind": "check_capacity",
                "exclude_job": 8
            }
        }]
    ])
}
