use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["agent.wake_conditions", {
            "action": {
                "kind": "evaluate",
                "row": {
                    "index": 0,
                    "total": 1
                },
                "prior": "ready",
                "check": {
                    "kind": "predicate",
                    "op": "gte",
                    "fallback": false,
                    "expected": {
                        "kind": "signed",
                        "n": 4
                    },
                    "actual": {
                        "kind": "signed",
                        "n": 4
                    }
                }
            },
            "expected": {
                "kind": "verdict",
                "status": "ready",
                "reason": "condition_met"
            }
        }],
        ["industrial.regional_charter", {
            "action": {
                "kind": "derive",
                "width": "bits64",
                "material_word": 4294967296,
                "quantity_word": 8,
                "start": 5,
                "duration": 10
            },
            "expected": {
                "kind": "demand",
                "material": "gear",
                "target": 12,
                "expires": 15,
                "per_unit": 2
            }
        }],
        ["supply.regional_recognition", {
            "action": {
                "kind": "epoch_pair",
                "rewarded": false,
                "consumed_qty": 20
            },
            "expected": {
                "kind": "read_assisted",
                "insert_pair": true,
                "credit": 24
            }
        }]
    ])
}
