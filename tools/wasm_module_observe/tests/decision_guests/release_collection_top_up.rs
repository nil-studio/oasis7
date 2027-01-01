use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["agent.claim_release", {
            "action": {
                "kind": "request",
                "claimer": 1,
                "target": 8,
                "epoch": 4,
                "row": {
                    "claim": {
                        "target": 8,
                        "owner": 1,
                        "release_requested_at_epoch": null
                    },
                    "release_cooldown_epochs": 3
                }
            },
            "expected": {
                "kind": "prepare_request",
                "claimer": 1,
                "target": 8,
                "write_key": 8,
                "requested_at_epoch": 4,
                "ready_at_epoch": 7
            }
        }],
        ["data.collection_settlement", {
            "action": {
                "electricity": 8,
                "data": 7,
                "electricity_cost": 3,
                "data_amount": 4
            },
            "expected": {
                "kind": "settled",
                "electricity": 5,
                "data": 11
            }
        }],
        ["starter.liveops_top_up", {
            "action": {
                "kind": "balances",
                "terms": {
                    "controller": 1,
                    "top_up_id": 2,
                    "amount": "5",
                    "epoch": 3
                },
                "source": "8",
                "target": "9"
            },
            "expected": {
                "kind": "prepare",
                "terms": {
                    "controller": 1,
                    "top_up_id": 2,
                    "amount": "5",
                    "epoch": 3
                },
                "source": "ecosystem_pool",
                "source_after": "3",
                "target": "restricted_starter_claim_liveops_pool",
                "target_after": "14"
            }
        }]
    ])
}
