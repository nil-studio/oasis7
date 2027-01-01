use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["module.release_submission", {
            "action": {
                "kind": "roles_end",
                "next_id": 0,
                "unique_roles": 0
            },
            "expected": {
                "kind": "submit",
                "request_id": 1,
                "defaults": [
                    "security",
                    "economy",
                    "runtime"
                ]
            }
        }],
        ["emergency.supply_request", {
            "action": {
                "kind": "counts",
                "requested": 4096,
                "controllers": 1024,
                "locations": 64
            },
            "expected": {
                "kind": "read_service",
                "pass": "stage",
                "index": 0
            }
        }],
        ["emergency.supply_maintenance", {
            "action": {
                "kind": "refund",
                "provider_electricity": 3,
                "remaining": 7
            },
            "expected": {
                "kind": "close",
                "electricity": 10,
                "active": false,
                "remaining": 0
            }
        }]
    ])
}
