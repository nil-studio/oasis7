use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["logistics.beacon_trade", {
            "action": {
                "kind": "paid",
                "side": "buy_material",
                "remaining": 9,
                "locked": 63,
                "revision": 3,
                "qty": 4,
                "payment": 28
            },
            "expected": {
                "kind": "filled",
                "remaining": 5,
                "locked": 35,
                "revision": 4,
                "closed": false
            }
        }],
        ["agent.task_admission", {
            "action": {
                "kind": "row",
                "pass": "publish_with_staged",
                "index": 2,
                "selected": 0,
                "in_scope": true
            },
            "expected": {
                "kind": "reject",
                "reason": "ambiguous canonical task control"
            }
        }],
        ["gameplay.threat_risk", {
            "action": {
                "kind": "war",
                "active": true,
                "intensity": 3
            },
            "expected": {
                "kind": "war",
                "entries": [
                    {
                        "target": "aggressor_alliance_id",
                        "prefix": "alliance:",
                        "score": 30
                    },
                    {
                        "target": "defender_alliance_id",
                        "prefix": "alliance:",
                        "score": 30
                    },
                    {
                        "target": "global",
                        "prefix": "global:war",
                        "score": 30
                    }
                ]
            }
        }]
    ])
}
