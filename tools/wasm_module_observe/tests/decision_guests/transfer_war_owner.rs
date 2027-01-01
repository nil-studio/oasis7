use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["logistics.resource_transfer_admission", {
            "action": {
                "entry": "emit_resource_transfer",
                "resource": "data",
                "amount": 7,
                "reads": [
                    {
                        "kind": "sender",
                        "found": true
                    },
                    {
                        "kind": "receiver",
                        "found": true
                    },
                    {
                        "kind": "lease",
                        "escrow": false
                    },
                    {
                        "kind": "distance",
                        "cm": 0
                    },
                    {
                        "kind": "identity",
                        "from": 1,
                        "to": 2
                    },
                    {
                        "kind": "grant",
                        "granted": true
                    },
                    {
                        "kind": "balance",
                        "available": 7
                    }
                ]
            },
            "expected": {
                "kind": "accepted",
                "same": false,
                "available": 7
            }
        }],
        ["gameplay.war_quote", {
            "action": {
                "kind": "finish",
                "intensity": 2,
                "attackers": {
                    "members": 2,
                    "reputation": 0
                },
                "defenders": {
                    "members": 2,
                    "reputation": 29
                },
                "now": 11,
                "latest": null,
                "pending": false,
                "affordable": true,
                "runway": null
            },
            "expected": {
                "kind": "projection",
                "path": "core_fallback",
                "attack": 22,
                "defense": 22,
                "margin": 0,
                "minimum": 2,
                "duration": 10,
                "status": "none",
                "blocked_until": 21,
                "attacker_wins": true,
                "outcome": "aggressor_wins",
                "risk": "resource_and_reputation_change",
                "alternative": "negotiate",
                "recommended": "declare_war"
            }
        }],
        ["agent.owner_budget_quote", {
            "action": {
                "kind": "derive",
                "quoted": [
                    5,
                    6,
                    7
                ],
                "remaining": [
                    5,
                    2,
                    1
                ],
                "payer": true,
                "upstream": false,
                "detail": true,
                "tick": 9,
                "until": 12
            },
            "expected": {
                "quoted": [
                    5,
                    6,
                    7
                ],
                "remaining": [
                    5,
                    2,
                    1
                ],
                "shortfalls": [
                    0,
                    4,
                    6
                ],
                "status": "insufficient",
                "reason": "resource_electricity_and_data_insufficient",
                "detail": true,
                "until": 12
            }
        }]
    ])
}
