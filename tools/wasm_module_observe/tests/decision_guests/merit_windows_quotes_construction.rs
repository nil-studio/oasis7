use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["agent.acquisition_merit", {
            "action": {
                "kind": "finish_pair",
                "forward": [
                    0,
                    140
                ],
                "reverse": [
                    0,
                    105
                ],
                "cycle_forward": 40,
                "cycle_reverse": 6,
                "threshold": 100
            },
            "expected": {
                "kind": "pair",
                "forward": 100,
                "reverse": 99,
                "minimum": 99,
                "qualified": false
            }
        }],
        ["gameplay.checkpoint_window", {
            "action": {
                "kind": "resolve",
                "due": {
                    "active": true,
                    "declared": 7,
                    "now": 9,
                    "open": 9,
                    "pending": 9
                },
                "prior": null,
                "required": 3,
                "pools": [
                    {
                        "index": 4,
                        "streak": 2,
                        "attack": 16,
                        "defense": 0,
                        "upkeep": 12,
                        "threshold": 15
                    }
                ]
            },
            "expected": {
                "kind": "resolved",
                "outcome": "attacker_wins_control",
                "transfer": true,
                "edits": [
                    {
                        "index": 5,
                        "streak": 3
                    }
                ]
            }
        }],
        ["agent.delegation_beacon_quote", {
            "action": {
                "kind": "slot",
                "requested_site": 2,
                "qty": 3,
                "row": {
                    "site": 2,
                    "status": "active",
                    "remaining": 1,
                    "currency": "electricity",
                    "side": "sell_material",
                    "unit_price": 5
                }
            },
            "expected": {
                "kind": "quote",
                "units": 15
            }
        }],
        ["industrial.construction_obligation", {
            "action": {
                "kind": "electricity",
                "requested": 11,
                "available": 17,
                "validate_materials": true
            },
            "expected": {
                "kind": "reserve",
                "after": 6,
                "scan_costs": true
            }
        }]
    ])
}
