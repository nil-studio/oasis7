use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["gameplay.frontier_window", {
            "action": {
                "kind": "step",
                "allowed": "micro_depot_anchor",
                "requested": "micro_depot_anchor",
                "now": 600
            },
            "expected": {
                "kind": "consumed",
                "executed_step": "micro_depot_anchor",
                "consumed_at_tick": 600,
                "tenure_or_sovereignty_granted": false,
                "public_baseline_published": true
            }
        }],
        ["agent.veteran_doctrine", {
            "action": {
                "kind": "override",
                "op": "mute",
                "card": {
                    "state": "active",
                    "pinned": true
                }
            },
            "expected": {
                "kind": "check_override_deck",
                "state": "muted",
                "pinned": false,
                "freeze_on_success": true
            }
        }],
        ["logistics.corridor_settlement", {
            "action": {
                "kind": "tail",
                "quantity": 6,
                "due": 6,
                "unit_price": 5,
                "held": {
                    "price": 5,
                    "collateral": 2,
                    "delivered": 5,
                    "last": 6
                },
                "blocked": false,
                "confirmed_storms": 0
            },
            "expected": {
                "kind": "close",
                "delivered": 5,
                "shortfall": 1,
                "completed_on_time": false,
                "paid": 25,
                "refund": 5,
                "released": 0,
                "compensated": 2,
                "disposition": "provider_shortfall_liquidated_compensation",
                "resolution_mode": "deterministic_corridor_auto"
            }
        }]
    ])
}
