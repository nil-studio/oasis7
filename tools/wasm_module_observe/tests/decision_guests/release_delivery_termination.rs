use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["module.release_application", {
            "action": {
                "kind": "request",
                "path": "hot",
                "status": "partially_approved"
            },
            "expected": {
                "kind": "check_freeze"
            }
        }],
        ["industrial.order_delivery", {
            "action": {
                "kind": "funding",
                "liquid": "1",
                "reserved": "650000000000",
                "slot": 3,
                "activation": "200000000000",
                "bond": "400000000000",
                "upkeep": "50000000000",
                "epoch": 5
            },
            "expected": {
                "kind": "prepare_manufactured",
                "contract_version": 1,
                "slot": 3,
                "funded_liquid": "650000000001",
                "upfront_liquid": "650000000000",
                "bond_liquid": "400000000000",
                "auto_restricted": "0",
                "upfront_restricted": "0",
                "bond_restricted": "0",
                "claimed_at_epoch": 5,
                "upkeep_paid_through_epoch": 5
            }
        }],
        ["industrial.job_termination", {
            "action": {
                "world": 1,
                "reference_world": 1,
                "reference": 2,
                "actor": 3,
                "binding": 4,
                "root": {
                    "reference": 2,
                    "owner": 3,
                    "binding": 4,
                    "first_sink": true,
                    "allows_termination": true,
                    "started": 7,
                    "factory": 8,
                    "recipe": 9,
                    "batches": 10
                },
                "reads": [
                    {
                        "kind": "pending",
                        "job_id": 7,
                        "job": {
                            "reference": 2,
                            "requester": 3,
                            "factory": 8,
                            "recipe": 9,
                            "batches": 10
                        }
                    },
                    {
                        "kind": "disposition",
                        "reference": 2,
                        "present": false
                    }
                ]
            },
            "expected": {
                "kind": "prepare_termination",
                "job_id": 7,
                "blocker_kind": "industrial_termination",
                "effect_role": "production_termination"
            }
        }]
    ])
}
