use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["agent.cognition_lease_close", {
            "action": {
                "kind": "close",
                "op": "settle",
                "reserved_amount": 100,
                "consumed_amount": 65,
                "prior_settled": 0,
                "available": 35,
                "reserved": 0
            },
            "expected": {
                "kind": "closed",
                "operation": "settle",
                "status": "settled",
                "reserved_amount": 100,
                "settled_amount": 65,
                "consumed_amount": 65,
                "released_amount": 0,
                "refunded_amount": 35,
                "compensated_amount": 0,
                "net_amount": 65,
                "reason": null,
                "available": 35,
                "reserved": 0
            }
        }],
        ["agent.cognition_refund", {
            "action": {
                "kind": "close",
                "available": 55,
                "settled": 65,
                "prior_refund": 35,
                "amount": 20
            },
            "expected": {
                "kind": "refunded",
                "available": 55,
                "consumed_amount": 65,
                "released_amount": 0,
                "refunded_amount": 20,
                "lease_refunded": 55,
                "net_amount": 45
            }
        }],
        ["agent.chat_intent_transition", {
            "action": {
                "kind": "replace",
                "current": {
                    "id": 9,
                    "status": "blocked"
                },
                "replaces": 9
            },
            "expected": {
                "kind": "append",
                "supersede": 9,
                "stages": [
                    "proposed",
                    "submitted",
                    "accepted"
                ]
            }
        }]
    ])
}
