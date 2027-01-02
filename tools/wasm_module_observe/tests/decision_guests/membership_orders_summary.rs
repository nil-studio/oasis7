use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["organization.membership_history", {
            "action": {
                "kind": "finish",
                "view": {
                    "present": true,
                    "open": false,
                    "found": false
                },
                "subject": "join",
                "now": 5,
                "event_ref": 11
            },
            "expected": {
                "kind": "join",
                "joined": 5,
                "event_ref": 11
            }
        }],
        ["power.order_matching", {
            "action": {
                "kind": "pair",
                "incoming": {
                    "id": 9,
                    "owner": 99,
                    "side": "buy",
                    "remaining": 15,
                    "limit": 5
                },
                "resting": {
                    "id": 8,
                    "owner": 88,
                    "side": "sell",
                    "remaining": 10,
                    "limit": 4
                }
            },
            "expected": {
                "kind": "probe",
                "amount": 10,
                "seller": 88,
                "buyer": 99,
                "sell": 4,
                "buy": 5,
                "sell_id": 8,
                "buy_id": 9
            }
        }],
        ["agent.harvest_summary", {
            "action": {
                "kind": "first",
                "row": {
                    "ordinal": 0,
                    "card": {
                        "priority": "prior_outcome_unknown",
                        "cut": 14,
                        "target": 7
                    }
                }
            },
            "expected": {
                "kind": "order",
                "display_priority": "deferred_behind_safety_reconciliation"
            }
        }]
    ])
}
