use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["industrial.lot_admission", {
            "action": {
                "kind": "inventory",
                "actor": 1,
                "material": 2,
                "unit": 3,
                "quantity": 2,
                "capacity": 10,
                "count": 3,
                "cursor": 1,
                "total": 4,
                "rows": [
                    {
                        "owner": 1,
                        "material": 2,
                        "unit": 3,
                        "remaining": 4
                    },
                    {
                        "owner": 1,
                        "material": 2,
                        "unit": 4,
                        "remaining": 30
                    }
                ]
            },
            "expected": {
                "kind": "check_provenance"
            }
        }],
        ["industrial.lot_release", {
            "action": {
                "kind": "balance",
                "current": 17,
                "amount": 5,
                "capacity": 22
            },
            "expected": {
                "kind": "prepare_release",
                "balance": 22,
                "remaining": 0
            }
        }],
        ["gameplay.storm_outcrop", {
            "action": {
                "kind": "derive",
                "status": "resolved",
                "crisis": "c:7",
                "site": " s ",
                "severity": 3,
                "resolved": 20,
                "ttl": 15,
                "prefix": [
                    4,
                    20
                ]
            },
            "expected": {
                "kind": "check_index",
                "outcrop_id": "outcrop:c:7:s",
                "site": "s",
                "material": "copper_ore",
                "quantity": 90,
                "available": 20,
                "expires": 35,
                "claimed": false
            }
        }]
    ])
}
