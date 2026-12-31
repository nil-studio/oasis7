use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["starter.slot_admission", {
            "action": {
                "kind": "canonical",
                "pinned": {
                    "factory_id": "f",
                    "tier": 2,
                    "recipe_slots": 1,
                    "tags": [
                        " B ",
                        "a",
                        "",
                        "b"
                    ]
                },
                "spec": {
                    "factory_id": "f",
                    "tier": 2,
                    "recipe_slots": 1,
                    "tags": [
                        "a",
                        "b"
                    ]
                }
            },
            "expected": "read_power"
        }],
        ["currency.genesis_allocation", {
            "action": {
                "plans": [
                    {
                        "bucket_id": "z",
                        "ratio_bps": 5000,
                        "recipient": "owner",
                        "cliff_epochs": 0,
                        "linear_unlock_epochs": 0
                    },
                    {
                        "bucket_id": "b",
                        "ratio_bps": 2500,
                        "recipient": "owner",
                        "cliff_epochs": 0,
                        "linear_unlock_epochs": 0
                    },
                    {
                        "bucket_id": "a",
                        "ratio_bps": 2500,
                        "recipient": "owner",
                        "cliff_epochs": 0,
                        "linear_unlock_epochs": 0
                    }
                ],
                "initial_supply": "11"
            },
            "expected": {
                "kind": "allocate",
                "shares": [
                    {
                        "index": 2,
                        "allocated_amount": "3"
                    },
                    {
                        "index": 1,
                        "allocated_amount": "2"
                    },
                    {
                        "index": 0,
                        "allocated_amount": "6"
                    }
                ]
            }
        }],
        ["emergency.supply_review", {
            "action": {
                "kind": "reserved",
                "reserved": 17,
                "amount": 6
            },
            "expected": {
                "kind": "cancelled",
                "reserved": 11,
                "allocation": 0,
                "decision": true
            }
        }]
    ])
}
