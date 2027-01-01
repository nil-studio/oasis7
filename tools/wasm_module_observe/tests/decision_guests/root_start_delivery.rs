use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["industrial.root_admission", {
            "action": {
                "kind": "slot",
                "profile": {
                    "id": "ore",
                    "version": "v1",
                    "digest": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                },
                "metadata": [
                    "unit",
                    "spec",
                    "quality",
                    "custody"
                ],
                "amount": 17,
                "duplicate": false
            },
            "expected": {
                "kind": "prepare_slot",
                "quantity": 17,
                "binding_revision": 1
            }
        }],
        ["industrial.job_start", {
            "action": {
                "kind": "authority",
                "binding": 4,
                "profile": 8,
                "now": 10,
                "row": {
                    "binding": 4,
                    "expires": 10,
                    "profile": 8
                }
            },
            "expected": {
                "kind": "next_parent"
            }
        }],
        ["emergency.supply_delivery", {
            "action": {
                "kind": "settle",
                "quantity": 2,
                "allocation": 3,
                "remaining": 7,
                "reserved": 5,
                "fulfilled": 1,
                "power": {
                    "remaining": 4,
                    "delivered": 8
                }
            },
            "expected": {
                "kind": "prepare_delivery",
                "create_power": false,
                "power_remaining": 6,
                "delivered": 10,
                "reserved": 3,
                "fulfilled": 3,
                "remaining": 5,
                "allocation": 1
            }
        }]
    ])
}
