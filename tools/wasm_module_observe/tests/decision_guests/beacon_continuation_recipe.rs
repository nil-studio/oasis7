use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["logistics.beacon_release", {
            "action": {
                "kind": "expire",
                "escrow": {
                    "side": "buy_material",
                    "settlement_currency": "main_token_oc",
                    "locked_escrow_balance": 9,
                    "revision": 3
                }
            },
            "expected": {
                "kind": "release",
                "transfer": "main_token_oc",
                "released_escrow_balance": 9,
                "previous_revision": 3,
                "new_revision": 4,
                "remaining_qty": 0,
                "locked_escrow_balance": 0,
                "terminal_status": "expired"
            }
        }],
        ["agent.continuation_budget", {
            "action": {
                "kind": "consume",
                "status": "pending",
                "remaining": 9,
                "spent": 3,
                "next_wake_tick": 4
            },
            "expected": {
                "kind": "requeue",
                "enter_waking": true,
                "remaining": 6,
                "next_wake_tick": 4
            }
        }],
        ["industrial.recipe_pacing", {
            "action": {
                "kind": "schedule",
                "context": {
                    "recipe": "recipe.smelter.iron_ingot",
                    "batches": 6,
                    "durability_ppm": 499999,
                    "tags": {
                        "quantum": null,
                        "surcharge_bps": null,
                        "ladder": false
                    }
                },
                "plan": {
                    "power": 60,
                    "ticks": 3
                },
                "catalog": {
                    "base": {
                        "power": 48,
                        "ticks": 1
                    },
                    "same_shape": true
                },
                "from_module_resolution": false,
                "is_emergency_power": false
            },
            "expected": {
                "kind": "priced",
                "terms": {
                    "power": 60,
                    "ticks": 3
                }
            }
        }]
    ])
}
