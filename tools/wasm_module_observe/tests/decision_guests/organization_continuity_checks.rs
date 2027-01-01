use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["organization.availability_interval", {
            "action": {
                "kind": "finalize_charged",
                "expected_from": 8,
                "through": 12,
                "event_binding": 2,
                "registration_binding": 2,
                "registration_receipt": 3,
                "target_last": {
                    "evidence": "unknown",
                    "through": 7,
                    "binding": 2,
                    "receipt": 3
                }
            },
            "expected": {
                "kind": "extend",
                "through": 12,
                "pause": "availability_unknown"
            }
        }],
        ["organization.activity_close", {
            "action": {
                "kind": "end_scan",
                "integrity": true,
                "now": 4,
                "close_cursor": 3,
                "started_at": 4,
                "pause": "gap"
            },
            "expected": {
                "kind": "complete",
                "through": 4,
                "restart": 4
            }
        }],
        ["organization.alliance_protection", {
            "action": {
                "kind": "legacy",
                "scan": "event",
                "subject": "dissolve",
                "id": 1,
                "row": {
                    "organization": 1,
                    "phase": "notice",
                    "disposition": "none"
                }
            },
            "expected": {
                "kind": "next_legacy",
                "scan": "event"
            }
        }]
    ])
}
