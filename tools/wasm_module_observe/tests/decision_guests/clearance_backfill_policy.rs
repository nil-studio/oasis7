use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["industrial.byproduct_clearance", {
            "action": {
                "kind": "quote",
                "electricity": 4,
                "stock": 7,
                "amount": 5,
                "tail": "",
                "chunk": " steel_scrap ",
                "last": true
            },
            "expected": {
                "kind": "check_scope",
                "quote": {
                    "requested_amount": 5,
                    "available_amount": 7,
                    "electricity_before": 4,
                    "electricity_cost": 3
                }
            }
        }],
        ["industrial.slag_backfill", {
            "action": {
                "kind": "quote",
                "base": 5,
                "requested": 2
            },
            "expected": {
                "kind": "read_quote_agent",
                "cost": {
                    "base": 5,
                    "offset": 2,
                    "slag": 8,
                    "net": 3
                }
            }
        }],
        ["agent.policy_settlement", {
            "action": {
                "kind": "settle",
                "last": {
                    "request": 9,
                    "disposition": "pending",
                    "planned": 7
                },
                "request": 9,
                "active": true,
                "revision": 2,
                "reserved": 7,
                "settled": 5,
                "cap": 10,
                "tick": 12,
                "seq": 14,
                "outcome": {
                    "kind": "applied",
                    "receipt": 21,
                    "delta": 6
                }
            },
            "expected": {
                "kind": "settled_policy",
                "request": 9,
                "revision": 3,
                "reserved": 0,
                "settled": 11,
                "tick": 12,
                "seq": 14,
                "disposition": "applied",
                "receipt": 21,
                "reason": null,
                "status": "completed",
                "event": {
                    "kind": "completed",
                    "committed_progress": 11,
                    "stop_cap": 10
                }
            }
        }],
        ["agent.policy_reconciliation", {
            "action": {
                "kind": "resolve",
                "request": 9,
                "last": {
                    "request": 9,
                    "disposition": "outcome_unknown",
                    "planned": 7
                },
                "evidence": {
                    "lookup": {
                        "commit": 3,
                        "status": "other",
                        "staged": false
                    },
                    "receipt": {
                        "commit": 3,
                        "receipt": 21,
                        "disposition": "applied",
                        "reason": null
                    }
                },
                "reasons": [
                    31,
                    32,
                    33
                ]
            },
            "expected": {
                "kind": "settle",
                "authority": {
                    "receipt": 21,
                    "disposition": "applied"
                },
                "outcome": {
                    "kind": "applied",
                    "receipt": 21,
                    "delta": 7
                }
            }
        }]
    ])
}
