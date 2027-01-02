use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["agent.cognition_provision", {
            "action": {
                "kind": "grant",
                "binding": 42,
                "allowance": 107,
                "tick": 9
            },
            "expected": {
                "kind": "stage_balance",
                "binding": 42,
                "available": 107,
                "reserved": 0,
                "issued_at_tick": 9
            }
        }],
        ["agent.cognition_reserve", {
            "action": {
                "kind": "reserve",
                "available": 0,
                "reserved": 7,
                "amount": 100
            },
            "expected": {
                "kind": "reserved",
                "status": "reserved",
                "operation": "reserve",
                "available": 0,
                "reserved": 107,
                "reserved_amount": 100,
                "settled_amount": 0,
                "consumed_amount": 0,
                "released_amount": 0,
                "refunded_amount": 0,
                "compensated_amount": 0,
                "net_amount": 0
            }
        }],
        ["agent.wake_revalidation", {
            "action": {
                "kind": "conditions_digest",
                "live": 6,
                "selected": 5
            },
            "expected": {
                "kind": "terminate",
                "status": "rejected",
                "reason": "cognition_wake_evidence_stale"
            }
        }]
    ])
}
