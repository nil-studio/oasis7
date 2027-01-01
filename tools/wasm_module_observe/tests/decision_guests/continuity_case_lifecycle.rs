use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["organization.case_open", {
            "action": {
                "kind": "current_clock",
                "origin": "voluntary_reorganization",
                "now": 5,
                "clock": 0
            },
            "expected": {
                "kind": "prepare_open",
                "origin": "voluntary_reorganization",
                "policy_version": 1,
                "revision": 1,
                "phase": "awaiting_notice",
                "disposition": "none",
                "opened_at_world_tick": 5,
                "opened_at_clock": 0,
                "trigger": null
            }
        }],
        ["organization.case_transition", {
            "action": {
                "kind": "end_notice",
                "revision": 8,
                "clock": 10081,
                "notified": 1,
                "latest": null
            },
            "expected": {
                "kind": "advance",
                "phase": "protection",
                "revision": 9,
                "start": 10081,
                "window": 43201,
                "end": 53281,
                "resume": null
            }
        }],
        ["organization.case_visibility", {
            "action": {
                "kind": "entry",
                "field": "remedy",
                "authorized": false
            },
            "expected": {
                "kind": "redact",
                "clear": [
                    "fact_ref",
                    "evidence_refs",
                    "supported_scope_refs"
                ],
                "null": "adjudication_ref",
                "zero": null
            }
        }]
    ])
}
