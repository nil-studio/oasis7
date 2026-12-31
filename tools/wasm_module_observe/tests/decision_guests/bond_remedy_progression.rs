use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["agent.claim_bond_settlement", {
            "action": {
                "kind": "reclaim",
                "bond": {
                    "locked": "101",
                    "restricted": "40",
                    "liquid": "61"
                },
                "arrears": "13",
                "penalty_bps": 2000
            },
            "expected": {
                "kind": "settlement",
                "collected": "13",
                "penalty": "17",
                "refunded": "71",
                "restricted": "10",
                "liquid": "61"
            }
        }],
        ["organization.remedy_admission", {
            "action": {
                "kind": "clock",
                "clock": 100,
                "revision": 7
            },
            "expected": {
                "kind": "admit",
                "admitted_at_clock": 100,
                "deadline_clock": 20260,
                "revision": 8
            }
        }],
        ["industrial.progression_stage", {
            "action": {
                "kind": "stage",
                "stable": true,
                "completed_jobs": 5,
                "completed_material_transits": 3,
                "electricity_tax_bps": 0,
                "data_tax_bps": 1,
                "refresh": {
                    "current": "scale_out",
                    "now": 42
                }
            },
            "expected": {
                "kind": "stage",
                "stage": "governance",
                "updated_at": 42
            }
        }]
    ])
}
