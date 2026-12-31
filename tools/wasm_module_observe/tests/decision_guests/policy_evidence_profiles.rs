use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["currency.policy_schedule", {
            "action": {
                "now": 4,
                "proposal_id": 9,
                "proposal": "approved",
                "symbol": "OC",
                "decimals": 9,
                "initial_supply": "100",
                "max_supply": "200",
                "min_rate_bps": 200,
                "max_rate_bps": 800,
                "base_rate_bps": 400,
                "target_stake_ratio_bps": 6000,
                "stake_feedback_gain_bps": 1000,
                "epochs_per_year": 365,
                "split_bps": [
                    6000,
                    2000,
                    1500,
                    500
                ],
                "burn_bps": [
                    3000,
                    5000,
                    2000
                ],
                "reads": [
                    {
                        "kind": "initial",
                        "amount": "100"
                    },
                    {
                        "kind": "total",
                        "amount": "150"
                    },
                    {
                        "kind": "genesis",
                        "exists": true
                    },
                    {
                        "kind": "circulating",
                        "amount": "120"
                    },
                    {
                        "kind": "issued",
                        "epoch": 4,
                        "exists": true
                    },
                    {
                        "kind": "issued",
                        "epoch": 5,
                        "exists": false
                    }
                ]
            },
            "expected": {
                "kind": "project",
                "epoch": 5,
                "total_supply": "150",
                "circulating_supply": "120"
            }
        }],
        ["emergency.supply_evidence", {
            "action": {
                "kind": "end",
                "index": 0,
                "total": [
                    100,
                    0,
                    0
                ],
                "missing": [
                    30,
                    0,
                    0
                ],
                "controllers": 10,
                "affected": 3,
                "places": 2,
                "recovered": true,
                "require_shortage": true
            },
            "expected": {
                "kind": "next_window",
                "recovered": false
            }
        }],
        ["industrial.release_profile_admission", {
            "action": {
                "products": 0,
                "recipes": 1,
                "factories": 0,
                "reads": [
                    {
                        "kind": "checked",
                        "family": "recipe",
                        "id": "r"
                    },
                    {
                        "kind": "present",
                        "family": "recipe",
                        "id": "r",
                        "exists": true
                    }
                ]
            },
            "expected": {
                "kind": "overwrite",
                "family": "recipe",
                "id": "r"
            }
        }]
    ])
}
