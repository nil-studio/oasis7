use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["agent.service_badges", {
            "action": {
                "kind": "settle",
                "state": {
                    "founder": null,
                    "radiation": 2,
                    "clutch": 0,
                    "streak": 3,
                    "best": 3
                },
                "fact": {
                    "kind": "courier",
                    "transit_loss": 0
                },
                "high_radiation": true,
                "electricity": 15,
                "threshold": 0
            },
            "expected": {
                "kind": "updated",
                "state": {
                    "founder": null,
                    "radiation": 3,
                    "clutch": 1,
                    "streak": 4,
                    "best": 4
                }
            }
        }],
        ["gameplay.checkpoint_supply", {
            "action": {
                "kind": "runway",
                "attack": 64,
                "defense": 45,
                "loss": 500,
                "upkeep": 12
            },
            "expected": {
                "kind": "preview",
                "attacker_windows": 3,
                "defender_windows": 3,
                "attacker_wins": false
            }
        }],
        ["industrial.delegation_recipe_quote", {
            "action": {
                "kind": "compare",
                "submitted": {
                    "batches": 6,
                    "consume": 11,
                    "produce": 12,
                    "byproducts": 13,
                    "power": 48,
                    "ticks": 1,
                    "reason": null
                },
                "base": {
                    "batches": 6,
                    "consume": 11,
                    "produce": 12,
                    "byproducts": 13,
                    "power": 48,
                    "ticks": 1,
                    "reason": null
                },
                "world": {
                    "batches": 6,
                    "consume": 11,
                    "produce": 12,
                    "byproducts": 13,
                    "power": 60,
                    "ticks": 3,
                    "reason": null
                },
                "preset": {
                    "batches": 6,
                    "consume": 11,
                    "produce": 12,
                    "byproducts": 13,
                    "power": 60,
                    "ticks": 3,
                    "reason": null
                }
            },
            "expected": {
                "kind": "domain_quote_plan_mismatch"
            }
        }]
    ])
}
