use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["agent.policy_owner_lifecycle", {
            "action": {
                "kind": "apply",
                "command": {
                    "kind": "create",
                    "grant": {
                        "id": 4,
                        "revision": 2
                    },
                    "guardrails": {
                        "electricity_floor": 3,
                        "max_batch_per_job": 2,
                        "max_transit_loss_bps": 50,
                        "min_durability_ppm": 100
                    },
                    "cap": 12
                },
                "current": null,
                "tick": 8,
                "seq": 9
            },
            "expected": {
                "kind": "validate_grant",
                "next": {
                    "grant": {
                        "id": 4,
                        "revision": 2
                    },
                    "change": {
                        "kind": "create",
                        "guardrails": {
                            "electricity_floor": 3,
                            "max_batch_per_job": 2,
                            "max_transit_loss_bps": 50,
                            "min_durability_ppm": 100
                        },
                        "cap": 12
                    }
                }
            }
        }],
        ["agent.policy_selection", {
            "action": {
                "kind": "row",
                "scope": {
                    "object": 7,
                    "action": "WorldRule",
                    "recipe": null
                },
                "first": 4,
                "ambiguous": false,
                "policy": {
                    "id": 5,
                    "status": "paused_by_owner",
                    "object": 7,
                    "allowed": [
                        "ScheduleRecipe",
                        "WorldRule"
                    ],
                    "recipe": 9
                }
            },
            "expected": {
                "kind": "next",
                "first": 4,
                "ambiguous": true
            }
        }],
        ["agent.sensor_survey_wear", {
            "action": {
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
            },
            "expected": {
                "kind": "debit",
                "outer_key": 9,
                "remaining_service_units": 0,
                "retirement": {
                    "retired_at_tick": 31,
                    "reason": "sensor_pack_service_units_exhausted"
                }
            }
        }]
    ])
}
