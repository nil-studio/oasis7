use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["agent.move_admission", {
            "action": {
                "kind": "scan",
                "purpose": {
                    "kind": "movement",
                    "from": {
                        "x_cm": 10,
                        "y_cm": 1,
                        "z_cm": 0
                    },
                    "has_rejection_cost": true
                },
                "to": {
                    "x_cm": -5,
                    "y_cm": 0,
                    "z_cm": 12
                },
                "index": 0,
                "total": 1,
                "row": {
                    "kind": "text",
                    "value": "10:1:0"
                }
            },
            "expected": {
                "kind": "move",
                "from": {
                    "x_cm": 10,
                    "y_cm": 1,
                    "z_cm": 0
                },
                "to": {
                    "x_cm": -5,
                    "y_cm": 0,
                    "z_cm": 12
                },
                "fee": "combined"
            }
        }],
        ["market.book_transition", {
            "action": {
                "kind": "page",
                "start": 2,
                "cursor": {
                    "target": {
                        "party": "buyer",
                        "order": 7
                    },
                    "length": 5,
                    "next": 2,
                    "removed": 1
                },
                "replies": [
                    {
                        "kind": "cancel"
                    },
                    {
                        "kind": "next_bid"
                    },
                    {
                        "kind": "cancel"
                    }
                ]
            },
            "expected": {
                "kind": "complete",
                "listing": "clear",
                "bids": "retain_survivors",
                "remove": [
                    2,
                    4
                ]
            }
        }],
        ["industrial.recipe_quote_outcome", {
            "action": {
                "kind": "downstream",
                "electricity_after": 9,
                "profile": {
                    "active": true,
                    "electricity_amount": 6
                }
            },
            "expected": {
                "kind": "affordability",
                "next_factory_build_electricity_cost": 6,
                "can_afford_next_factory_build": true,
                "followup_transfer_reserve_electricity": 4,
                "can_afford_followup_transfer": true,
                "can_afford_build_and_transfer": false
            }
        }]
    ])
}
