use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["industrial.container_configuration", {
            "action": {
                "kind": "drain",
                "configuration": 17,
                "result": {
                    "kind": "done"
                }
            },
            "expected": {
                "kind": "finalize",
                "event": 17
            }
        }],
        ["agent.mount_readiness", {
            "action": {
                "kind": "commission_capability_logistics_drone",
                "agent": 1,
                "assembler_site": 7
            },
            "expected": {
                "kind": "selected",
                "item": "logistics_drone",
                "target": {
                    "class": "site",
                    "id": 7
                }
            }
        }],
        ["power.facility_candidate", {
            "action": {
                "kind": "progression",
                "built": false,
                "in_flight": true,
                "result": {
                    "kind": "block_legacy"
                }
            },
            "expected": {
                "kind": "occupied",
                "unlocked": false
            }
        }]
    ])
}
