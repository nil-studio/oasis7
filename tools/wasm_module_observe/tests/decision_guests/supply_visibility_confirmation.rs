use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["emergency.supply_publication", {
            "action": {
                "kind": "terms",
                "proposed_source": 5,
                "stored_source": 5,
                "owner_source": 5,
                "contract_time": 100,
                "now": 700,
                "actor": 7,
                "operator": 9,
                "beneficiary": 7
            },
            "expected": {
                "kind": "verify_owner"
            }
        }],
        ["emergency.supply_visibility", {
            "action": {
                "kind": "reviewer",
                "viewer": {
                    "reader": 7
                },
                "reviewer": 7,
                "need_id": 4
            },
            "expected": {
                "kind": "include_need",
                "key": 4
            }
        }],
        ["industrial.order_confirmation", {
            "action": {
                "kind": "principal",
                "source_found": true,
                "quoted_at": 10
            },
            "expected": {
                "kind": "hash_quote",
                "policy_version": 1,
                "recipe_id": "recipe.assembler.agent_mk1",
                "quoted_at": 10,
                "expires_at": 15,
                "inputs": [
                    [
                        "alloy_plate",
                        8
                    ],
                    [
                        "control_chip",
                        4
                    ],
                    [
                        "module_rack",
                        1
                    ],
                    [
                        "motor_mk1",
                        4
                    ],
                    [
                        "sensor_pack",
                        2
                    ]
                ],
                "electricity": 48
            }
        }]
    ])
}
