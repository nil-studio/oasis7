use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["organization.enable", {
            "action": {
                "kind": "shares",
                "members": [
                    8,
                    1
                ],
                "shares": [
                    [
                        8,
                        6000
                    ],
                    [
                        1,
                        4000
                    ]
                ]
            },
            "expected": {
                "kind": "build_roster"
            }
        }],
        ["organization.activity_registration", {
            "action": {
                "kind": "agreement",
                "actor": 1,
                "contract": 2,
                "now": 60,
                "latest": {
                    "id": 2,
                    "creator": 1,
                    "counterparty": 7,
                    "atomic_exchange": true,
                    "accepted": true,
                    "expires": 60,
                    "settlement": 1,
                    "stake": 0
                }
            },
            "expected": {
                "kind": "hash_terms"
            }
        }],
        ["organization.estate_deposit", {
            "action": {
                "kind": "manifest",
                "expected": 7,
                "current": 7,
                "count": 65535,
                "held_in_trust": true
            },
            "expected": {
                "kind": "append_and_stable_sort_by_ref",
                "capacity": 65536,
                "version": 1,
                "held_in_trust": true,
                "disposed": false
            }
        }]
    ])
}
