use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["agent.interface_fulfillment", {
            "action": {
                "kind": "debit",
                "quantity": 1
            },
            "expected": {
                "kind": "prepay_cleanup",
                "remaining": 0
            }
        }],
        ["gameplay.spatial_crisis", {
            "action": {
                "kind": "register",
                "crisis_id": "rain-9",
                "crisis_kind": "rain",
                "edge_id": null,
                "window": {
                    "forecast": 10,
                    "from": 12,
                    "until": 15
                },
                "min_lead_ticks": 0,
                "power_attenuation_bps": 10000,
                "now": 12
            },
            "expected": {
                "kind": "read_registry",
                "min_lead_ticks": 1,
                "status": "active"
            }
        }],
        ["industrial.build_progression", {
            "action": {
                "kind": "receipt",
                "target": {
                    "kind": "builder",
                    "factory_id": "parcel",
                    "recipe_id": "recipe"
                },
                "ledger": "site:a",
                "row": {
                    "factory_id": "parcel",
                    "recipe_id": "recipe",
                    "output_ledger": "site:a",
                    "accepted_batches": 1
                }
            },
            "expected": {
                "kind": "read_produce"
            }
        }]
    ])
}
