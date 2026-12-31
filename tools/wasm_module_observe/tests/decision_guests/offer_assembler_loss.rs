use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["starter.offer_admission", {
            "action": {
                "kind": "material",
                "slots": 128,
                "amount": 2
            },
            "expected": {
                "kind": "read_stock",
                "required": 256
            }
        }],
        ["industrial.assembler_feasibility", {
            "action": {
                "kind": "history",
                "now": 19,
                "receipt": true,
                "last_recipe": "recipe.smelter.iron_ingot",
                "completed_jobs": 1,
                "has_snapshot": true
            },
            "expected": {
                "kind": "read_snapshot",
                "receipt": true
            }
        }],
        ["logistics.spatial_loss", {
            "action": {
                "kind": "row",
                "fold": {
                    "multiplier": 16000,
                    "surcharge": 75
                },
                "effective": {
                    "route_loss_multiplier_bps": 12000,
                    "route_loss_surcharge_bps_per_km": 25,
                    "power_attenuation_bps": 1500,
                    "ambient_wear_multiplier_bps": 12500
                },
                "probe": {
                    "kind": "chunk",
                    "anchor": [
                        -1,
                        2,
                        3
                    ],
                    "endpoint": [
                        -1,
                        2,
                        3
                    ]
                }
            },
            "expected": {
                "kind": "next_row",
                "fold": {
                    "multiplier": 16000,
                    "surcharge": 100
                }
            }
        }]
    ])
}
