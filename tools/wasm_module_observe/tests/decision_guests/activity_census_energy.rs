use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["organization.activity_settlement", {
            "action": {
                "kind": "receipt",
                "organization": 5,
                "key": 8,
                "now": 30,
                "present": false
            },
            "expected": {
                "kind": "record",
                "organization": 5,
                "key": 8,
                "world_tick": 30,
                "external_atomic_exchange_settlement": true
            }
        }],
        ["organization.census_selection", {
            "action": {
                "kind": "clock",
                "latest": {
                    "source": 9,
                    "clock": 5
                },
                "source": 1,
                "clock": 5,
                "covered": true
            },
            "expected": {
                "kind": "next_activity",
                "latest": {
                    "source": 1,
                    "clock": 5
                }
            }
        }],
        ["emergency.essential_consumption", {
            "action": {
                "kind": "power",
                "actor": 2,
                "quantity": 4,
                "row": {
                    "beneficiary": 2,
                    "remaining": 8
                },
                "latest": 4
            },
            "expected": {
                "kind": "debit",
                "remaining": 0
            }
        }],
        ["power.owner_energy_loop", {
            "action": {
                "kind": "finish",
                "totals": {
                    "plants": 1,
                    "stalled": 1,
                    "miners": 1,
                    "gross": 18,
                    "demand": 5
                }
            },
            "expected": {
                "kind": "projection",
                "totals": {
                    "plants": 1,
                    "stalled": 1,
                    "miners": 1,
                    "gross": 18,
                    "demand": 5
                },
                "net_electricity_per_tick": 13,
                "positive_net_self_sustaining": true
            }
        }]
    ])
}
