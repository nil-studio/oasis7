use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["industrial.output_capacity", {
            "action": {
                "kind": "fit",
                "capacity": 10,
                "committed": 7,
                "incoming": 3,
                "last": true
            },
            "expected": {
                "kind": "admit"
            }
        }],
        ["emergency.supply_observation", {
            "action": {
                "kind": "cover",
                "rows": [
                    {
                        "beneficiary": "b",
                        "obligation": "a",
                        "balance": 6,
                        "normal": 7,
                        "electricity_per_interval": 4
                    },
                    {
                        "beneficiary": "b",
                        "obligation": "b",
                        "balance": 6,
                        "normal": 1,
                        "electricity_per_interval": 4
                    }
                ]
            },
            "expected": {
                "kind": "covered",
                "rows": [
                    {
                        "coverage": 4,
                        "balance": 2,
                        "normal": 11
                    },
                    {
                        "coverage": 2,
                        "balance": 0,
                        "normal": 3
                    }
                ]
            }
        }],
        ["organization.successor", {
            "action": {
                "kind": "rank",
                "current": {
                    "joined": 8,
                    "submission_order": 3,
                    "id": "alpha"
                },
                "best": {
                    "joined": 8,
                    "submission_order": 3,
                    "id": "beta"
                }
            },
            "expected": {
                "kind": "replace"
            }
        }]
    ])
}
