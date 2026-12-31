use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["organization.remedy_resolution", {
            "action": {
                "kind": "approved",
                "outcome": "partially_supported",
                "reclaim": true,
                "phase": "cancelled"
            },
            "expected": {
                "kind": "fund_resolution"
            }
        }],
        ["starter.package_quote", {
            "action": {
                "input_batches": 16,
                "reads": [
                    {
                        "kind": "factory",
                        "build_cost": [
                            {
                                "kind": "ore",
                                "amount": 2
                            },
                            {
                                "kind": "ore",
                                "amount": 3
                            },
                            {
                                "kind": " ",
                                "amount": 1
                            }
                        ]
                    },
                    {
                        "kind": "recipe",
                        "power_required": 7
                    },
                    {
                        "kind": "maintenance",
                        "stacks": [
                            {
                                "kind": "oil",
                                "amount": 1
                            },
                            {
                                "kind": "ore",
                                "amount": 4
                            }
                        ]
                    }
                ]
            },
            "expected": {
                "kind": "quote",
                "materials": {
                    " ": 1,
                    "oil": 16,
                    "ore": 69
                },
                "electricity": 112
            }
        }],
        ["starter.ring_unlock", {
            "action": {
                "kind": "build",
                "slot": {
                    "factory": "F",
                    "site": "S"
                },
                "pending": true,
                "row": {
                    "factory": "G",
                    "site": "S"
                }
            },
            "expected": {
                "kind": "read_claims",
                "built": true
            }
        }]
    ])
}
