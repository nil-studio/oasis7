use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["power.site_attenuation", {
            "action": {
                "kind": "page",
                "gross": 101,
                "now": 7,
                "site": [
                    -1,
                    0,
                    3
                ],
                "remaining": 1,
                "peak_bps": 0,
                "rows": [
                    {
                        "chunk": [
                            -1,
                            0,
                            3
                        ],
                        "status": "forecast",
                        "forecast_tick": 5,
                        "active_from_tick": 7,
                        "active_until_tick": 9,
                        "power_attenuation_bps": 2500
                    }
                ]
            },
            "expected": {
                "kind": "output",
                "amount": 75
            }
        }],
        ["currency.node_points_bridge", {
            "action": {
                "budget": "9",
                "settlements": [
                    {
                        "node_id": "a",
                        "awarded_points": 1
                    },
                    {
                        "node_id": "z",
                        "awarded_points": 4
                    },
                    {
                        "node_id": "ignored",
                        "awarded_points": 0
                    }
                ]
            },
            "expected": {
                "kind": "allocate",
                "total": "9",
                "shares": [
                    {
                        "node_id": "a",
                        "amount": "1"
                    },
                    {
                        "node_id": "z",
                        "amount": "8"
                    }
                ]
            }
        }],
        ["logistics.tariff_settlement", {
            "action": {
                "kind": "share",
                "remaining": 3,
                "accrued": 24
            },
            "expected": {
                "kind": "read_owner",
                "credit": 3,
                "remaining": 0
            }
        }]
    ])
}
