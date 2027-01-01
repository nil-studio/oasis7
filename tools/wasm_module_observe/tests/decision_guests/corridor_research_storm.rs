use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["logistics.corridor_activation", {
            "action": {
                "kind": "funding",
                "price": [
                    0,
                    60
                ],
                "collateral": [
                    0,
                    24
                ],
                "operational": 3,
                "closure": 2,
                "receiver_data": 65,
                "provider_data": 24
            },
            "expected": {
                "kind": "escrow",
                "receiver_debit": 65,
                "provider_debit": 24
            }
        }],
        ["industrial.duo_research", {
            "action": {
                "kind": "payer",
                "balance": [
                    58710,
                    456
                ]
            },
            "expected": {
                "kind": "activated",
                "balance": [
                    0,
                    0
                ],
                "locked_operational": [
                    25750,
                    200
                ],
                "operational": {
                    "transitions": 24,
                    "balance": [
                        24720,
                        192
                    ]
                },
                "closure": {
                    "transitions": 32,
                    "balance": [
                        32960,
                        256
                    ]
                }
            }
        }],
        ["gameplay.storm_mutual_aid", {
            "action": {
                "kind": "share",
                "pot": "100",
                "total": "180",
                "amount": "60",
                "ordinal": 0,
                "distributed": "0"
            },
            "expected": {
                "kind": "floor",
                "amount": "33",
                "distributed": "33",
                "rank": [
                    "340282366920938463463374607431768211395",
                    0
                ]
            }
        }]
    ])
}
