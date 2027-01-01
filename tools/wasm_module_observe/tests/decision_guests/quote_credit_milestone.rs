use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["logistics.transfer_quote_outcome", {
            "action": {
                "kind": "project",
                "facts": {
                    "route": "suspended",
                    "amount": 20,
                    "source": 19,
                    "destination": 3,
                    "raw_loss": 1,
                    "raw_received": 19,
                    "target_stack_fits": false,
                    "inflight_available": false,
                    "path_available": false,
                    "electricity": 39,
                    "tariff": 40,
                    "direct_colocated": false,
                    "distance_km": 100,
                    "now": 7,
                    "ticks_until_arrival": 1
                }
            },
            "expected": {
                "kind": "quote",
                "submission_feasible": false,
                "sent_amount": 0,
                "expected_loss_amount": 0,
                "expected_received_amount": 0,
                "source_amount_after": 19,
                "destination_expected_amount_after": 3,
                "ready_at": 9,
                "recommendation": "route_unavailable",
                "conditional": true
            }
        }],
        ["currency.node_credit_budget", {
            "action": {
                "kind": "charge",
                "minted": 3,
                "budget": {
                    "cap": 7,
                    "allocated": 2,
                    "remaining": 8
                }
            },
            "expected": {
                "kind": "debit",
                "allocated": 5,
                "remaining": 5
            }
        }],
        ["starter.first_production", {
            "action": {
                "kind": "scale",
                "amount": 8,
                "published": 2,
                "accepted": 3
            },
            "expected": {
                "kind": "set_expected",
                "amount": 12
            }
        }]
    ])
}
