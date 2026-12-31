use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["agent.standing_policy", {
            "action": {
                "settled": 4,
                "reserved": 3,
                "cap": 10,
                "planned": 3,
                "min_quantum": 1,
                "input_sufficient": true,
                "limit": 8,
                "spent": 6,
                "quoted": 2,
                "batches": 2,
                "max_batches": 2,
                "electricity": 9,
                "cost": 4,
                "floor": 5,
                "loss_bps": 7,
                "max_loss_bps": 7,
                "durability_ppm": 6,
                "min_durability_ppm": 6
            },
            "expected": {
                "kind": "admit",
                "next_reserved": 6
            }
        }],
        ["currency.endogenous_fee", {
            "action": {
                "fee_kind": "module_fee",
                "amount": "340282366920938463463374607431768211455",
                "gas_base_fee_burn_bps": 0,
                "slash_burn_bps": 0,
                "module_fee_burn_bps": 10000
            },
            "expected": {
                "kind": "split",
                "burn_amount": "34028236692093846346337460743176821",
                "treasury_amount": "340248338684246369617028269971025034634"
            }
        }],
        ["gameplay.policy_admission", {
            "action": {
                "kind": "proposal",
                "operator": "A",
                "proposer": "A",
                "passed": true,
                "weight": 3
            },
            "expected": {
                "kind": "check_terms"
            }
        }],
        ["module.lifecycle_fees", {
            "action": {
                "kind": "compile",
                "width": "bits64",
                "source_bytes": 1,
                "wasm_bytes": 2048
            },
            "expected": {
                "kind": "electricity",
                "amount": 3
            }
        }],
        ["gameplay.crisis_resolution", {
            "action": {
                "now": 7,
                "success": false,
                "reads": [
                    {
                        "resolver": true
                    },
                    {
                        "key": " c "
                    },
                    {
                        "crisis": {
                            "active": true,
                            "severity": 0,
                            "expires_at": 7
                        }
                    },
                    {
                        "strategy": " cool "
                    }
                ]
            },
            "expected": {
                "kind": "resolve",
                "crisis_id": "c",
                "strategy": "cool",
                "impact": -10
            }
        }],
        ["gameplay.meta_progress", {
            "action": {
                "kind": "apply",
                "track": "work",
                "points": 81,
                "achievement": "tier.work.gold",
                "track_points": 19,
                "total_points": 20,
                "tiers": null,
                "achievements": []
            },
            "expected": {
                "kind": "updated",
                "track_points": 100,
                "total_points": 101,
                "tiers": [
                    "bronze",
                    "gold",
                    "silver"
                ],
                "achievements": [
                    "tier.work.bronze",
                    "tier.work.gold",
                    "tier.work.silver"
                ]
            }
        }],
        ["data.collection", {
            "action": {
                "electricity_cost": 8,
                "data_amount": 1,
                "reads": [
                    {
                        "collector": true
                    },
                    {
                        "unbuilt_lease": false
                    },
                    {
                        "electricity": 7
                    }
                ]
            },
            "expected": {
                "kind": "insufficient",
                "requested": 8,
                "available": 7
            }
        }],
        ["data.permission", {
            "action": {
                "op": "revoke",
                "owner": "owner",
                "grantee": "peer",
                "exists": [
                    true,
                    true
                ],
                "comparison_paid": true
            },
            "expected": {
                "kind": "revoke"
            }
        }],
        ["agent.interface_expansion", {
            "action": {
                "kind": "expand",
                "slots": 127,
                "level": 65535
            },
            "expected": {
                "kind": "expanded",
                "slots": 128,
                "level": 65535
            }
        }]
    ])
}
