use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["industrial.output_buffer", {
            "action": {
                "kind": "buffer",
                "row": {
                    "key": 9,
                    "amount": 3
                },
                "available": 3
            },
            "expected": {
                "kind": "read_destination",
                "row": {
                    "key": 9,
                    "amount": 3
                }
            }
        }],
        ["industrial.output_occupancy", {
            "action": {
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
            },
            "expected": {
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
            }
        }],
        ["industrial.recipe_slots", {
            "action": {
                "kind": "slot",
                "base": 1,
                "factory": 2,
                "row": {
                    "rack": true,
                    "active": true,
                    "remaining": 1,
                    "factory": 2
                }
            },
            "expected": {
                "kind": "effective",
                "slots": 2
            }
        }],
        ["agent.sensor_freshness", {
            "action": {
                "kind": "finish",
                "count": 2,
                "assessed_tick": 10,
                "base_ttl_ticks": 12,
                "now": 47
            },
            "expected": {
                "kind": "freshness",
                "assessed_tick": 10,
                "base_ttl_ticks": 12,
                "sensor_bonus_ttl_ticks": 24,
                "fresh_until_tick": 46,
                "is_fresh_at_current_tick": false,
                "active_sensor_pack_slots": 2,
                "hazard_forecast_eligible": true
            }
        }]
    ])
}
