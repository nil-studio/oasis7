use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["industrial.output_container", {
            "action": {
                "kind": "blocker",
                "key": 9,
                "planned": 3,
                "limit": null,
                "distinct": 4,
                "slots": 2
            },
            "expected": {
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
            }
        }],
        ["industrial.subsurface_reveal", {
            "action": {
                "kind": "split",
                "amount": 6,
                "balance": 3,
                "reserved": 0,
                "extra": 0,
                "occupied": true,
                "distinct": 1,
                "slots": 1,
                "capacity": 5
            },
            "expected": {
                "kind": "partition",
                "delivered": 2,
                "held": 4,
                "extra": 2,
                "occupy": false
            }
        }],
        ["gameplay.war_admission", {
            "action": {
                "kind": "balance",
                "intensity": 10,
                "electricity": 52,
                "data": 38
            },
            "expected": {
                "kind": "declare",
                "intensity": 10,
                "electricity": 52,
                "data": 38
            }
        }]
    ])
}
