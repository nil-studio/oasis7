use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["industrial.research_closure", {
            "action": {
                "kind": "close",
                "expired": false,
                "allocated": false,
                "completed": [
                    true,
                    null,
                    null,
                    true,
                    null,
                    null,
                    null,
                    null
                ],
                "template": "duo_lead_support7000_3000",
                "now": 19,
                "operational": {
                    "transitions": 18,
                    "balance": [
                        18540,
                        144
                    ]
                },
                "closure": {
                    "transitions": 32,
                    "balance": [
                        32960,
                        256
                    ]
                }
            },
            "expected": {
                "kind": "read_payer",
                "epoch": 1,
                "operational_steps": 2,
                "closure_steps": 15,
                "operational_refund": [
                    16480,
                    128
                ],
                "closure_refund": [
                    17510,
                    136
                ],
                "refund": [
                    33990,
                    264
                ],
                "blocked": null,
                "allocation": {
                    "shares_bps": [
                        7000,
                        3000
                    ],
                    "rights_revision": 1,
                    "handoff_ready_at_tick": 19,
                    "handoff_ready": true,
                    "jury_panel_locked": false
                }
            }
        }],
        ["industrial.blueprint_rights", {
            "action": {
                "kind": "quote",
                "bps": 1000,
                "electricity": 11,
                "electricity_floor": 3,
                "loss": 10,
                "loss_floor": 10,
                "input_mass": 15,
                "output_mass": 5
            },
            "expected": {
                "kind": "discounted",
                "electricity": 10,
                "loss": 10,
                "bps": 1000
            }
        }],
        ["gameplay.outcome_bounty", {
            "action": {
                "kind": "prepare_funding",
                "attempted": "0",
                "requested": "7",
                "liquid": "7",
                "restricted": "10",
                "held": "2"
            },
            "expected": {
                "kind": "funding",
                "attempted": "0",
                "requested": "7",
                "liquid": "7",
                "restricted": "10",
                "held": "2"
            }
        }]
    ])
}
