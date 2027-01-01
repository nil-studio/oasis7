use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["industrial.substitution_candidate", {
            "action": {
                "kind": "plan",
                "material": 6,
                "remaining": 8,
                "source_required": 8,
                "baseline": 1,
                "impacts": 2
            },
            "expected": {
                "kind": "read_ledger",
                "candidate": "profile_substitute",
                "native_source_quantity": null,
                "source_material_kind": 6,
                "causal_equivalent": false,
                "conversion_required": true,
                "source_remaining": 8
            }
        }],
        ["industrial.substitution_confirmation", {
            "action": {
                "kind": "outcomes",
                "count": 3,
                "rows": [
                    {
                        "kind": "ready",
                        "key": 7,
                        "recheck": 22
                    },
                    {
                        "kind": "blocked",
                        "diagnostic": 9
                    },
                    {
                        "kind": "ready",
                        "key": 2,
                        "recheck": 15
                    }
                ]
            },
            "expected": {
                "kind": "read_profile",
                "candidates": [
                    7,
                    2
                ],
                "blocker": 9,
                "missing_authority": false,
                "next_recheck": 15
            }
        }],
        ["industrial.substitution_execution", {
            "action": {
                "kind": "source",
                "remaining": 9,
                "required": 6,
                "target": 4
            },
            "expected": {
                "kind": "import_escrow_lot",
                "source_remaining": 3,
                "quantity": 4
            }
        }]
    ])
}
