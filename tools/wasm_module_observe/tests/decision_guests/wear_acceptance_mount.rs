use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["industrial.site_wear", {
            "action": {
                "kind": "page",
                "now": 5,
                "site": {
                    "material": "metal",
                    "chunk": [
                        -1,
                        0,
                        4
                    ]
                },
                "remaining": 1,
                "peak_bps": 10000,
                "rows": [
                    {
                        "chunk": [
                            -1,
                            0,
                            4
                        ],
                        "status": "forecast",
                        "forecast_tick": 3,
                        "active_from_tick": 5,
                        "active_until_tick": 8,
                        "ambient_wear_multiplier_bps": 12500
                    }
                ]
            },
            "expected": {
                "kind": "wear",
                "site_wear_bps": 37500
            }
        }],
        ["industrial.product_acceptance", {
            "action": {
                "kind": "attempt",
                "actor": 1,
                "stack": 2,
                "receipt_module": null,
                "attempt": {
                    "actor": 1,
                    "stack": 2,
                    "module": 3
                }
            },
            "expected": {
                "kind": "interrupted",
                "module": 3
            }
        }],
        ["agent.capability_mount", {
            "action": {
                "kind": "material",
                "item": "logistics_drone",
                "balance": 1
            },
            "expected": {
                "kind": "prepare_transfer",
                "material": "logistics_drone",
                "sink_site": "__m4_commissioned_capability_sink__",
                "amount": 1,
                "distance_km": 0,
                "priority": "standard"
            }
        }]
    ])
}
