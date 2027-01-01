use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["logistics.material_handoff", {
            "action": {
                "kind": "locations",
                "source": {
                    "location": 1,
                    "site": 2,
                    "owner": 4
                },
                "target": {
                    "location": 1,
                    "site": 3,
                    "owner": 5
                }
            },
            "expected": {
                "kind": "direct",
                "location": 1,
                "source_site": 2,
                "target_site": 3,
                "effective_owner": 4,
                "quote_target": 3
            }
        }],
        ["gameplay.electorate_weight", {
            "action": {
                "snapshot_tick": 5,
                "reputation_score": 22,
                "profile": {
                    "stake_locked": 49,
                    "warmup_until_tick": 5,
                    "status": "active"
                }
            },
            "expected": {
                "vote_weight_cap": 9
            }
        }],
        ["agent.wake_selection", {
            "action": {
                "kind": "rank",
                "tick": 10,
                "logical_tick": 9,
                "aging_after_ticks": 2,
                "agents": 3,
                "cursor": 1,
                "start": 4,
                "wakes": [
                    {
                        "agent": 0,
                        "continuation": 3,
                        "next_wake_tick": 8,
                        "starvation_deadline_tick": 14,
                        "eligible_since_tick": 4,
                        "initial_priority": 0,
                        "wake_seq": 6
                    }
                ]
            },
            "expected": {
                "kind": "ranked",
                "logical_tick": 10,
                "next_start": 5,
                "keys": [
                    [
                        1,
                        8,
                        4,
                        14,
                        1,
                        0,
                        3,
                        6,
                        4
                    ]
                ]
            }
        }]
    ])
}
