use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["organization.estate_settlement", {
            "action": {
                "kind": "advance_approved",
                "stage": "none",
                "clock": 900,
                "revision": 4
            },
            "expected": {
                "kind": "advance",
                "stage": "frozen",
                "started_at_clock": 900,
                "revision": 5
            }
        }],
        ["agent.micro_depot", {
            "action": {
                "kind": "slot",
                "site": 3,
                "pass": {
                    "kind": "select"
                },
                "row": {
                    "outer_key": 7,
                    "item": "factory_core",
                    "active": true,
                    "units": 2,
                    "target_site": 3
                }
            },
            "expected": {
                "kind": "retire",
                "outer_key": 7,
                "units": 0
            }
        }],
        ["economic.contract_settlement", {
            "action": {
                "now": 30,
                "transfer": 10,
                "tax": 2,
                "reward_creator": 2,
                "reward_counterparty": 3,
                "reads": [
                    {
                        "kind": "contract",
                        "found": true,
                        "accepted": true,
                        "service": false
                    },
                    {
                        "kind": "operator",
                        "exists": true
                    },
                    {
                        "kind": "balance",
                        "party": "creator",
                        "value": 17
                    },
                    {
                        "kind": "compared",
                        "equal": true
                    },
                    {
                        "kind": "treasury",
                        "value": 8
                    },
                    {
                        "kind": "reputation",
                        "party": "creator",
                        "value": 10
                    },
                    {
                        "kind": "reputation",
                        "party": "counterparty",
                        "value": 10
                    },
                    {
                        "kind": "window",
                        "party": "creator",
                        "value": {
                            "started_at": 10,
                            "awarded": 4
                        }
                    },
                    {
                        "kind": "final_work"
                    }
                ],
                "success": true
            },
            "expected": {
                "kind": "settle",
                "creator": {
                    "balance": 15,
                    "reputation": 13,
                    "window": {
                        "started_at": 30,
                        "awarded": 5
                    }
                },
                "counterparty": {
                    "balance": null,
                    "reputation": null,
                    "window": null
                },
                "treasury": 10,
                "pair_settled_at": 30
            }
        }]
    ])
}
