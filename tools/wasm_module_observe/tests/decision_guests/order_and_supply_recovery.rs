use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["industrial.order_recovery", {
            "action": {
                "kind": "lifecycle",
                "phase": "disposed",
                "started": false,
                "work": 0,
                "produced": false,
                "delivered": false,
                "pending": false,
                "confirmed_at": 8,
                "refunded_at": 7
            },
            "expected": {
                "kind": "refund_incomplete"
            }
        }],
        ["industrial.order_visibility", {
            "action": {
                "kind": "status",
                "row": {
                    "phase": "cancelled",
                    "refund_pending": true,
                    "refunded_at": null,
                    "completed_work_ticks": 0,
                    "ready_at": 19,
                    "started_at": null,
                    "blocked_at": null,
                    "produced_at": null
                },
                "readable": false,
                "blocker": null
            },
            "expected": {
                "kind": "status",
                "phase": "cancelled",
                "refund_pending": true,
                "refunded_at": null,
                "completed_work_ticks": 0,
                "ready_at": 19,
                "production_deadline": null,
                "delivery_deadline": null,
                "blocker": null,
                "next_step": "restore_original_owner_source_for_frozen_refund"
            }
        }],
        ["logistics.legacy_supply_recovery", {
            "action": {
                "kind": "settle",
                "input": 9,
                "delivered": 6,
                "line": {
                    "reserved": 9,
                    "fulfilled": 3
                }
            },
            "expected": {
                "kind": "stage_settlement",
                "reserved": 0,
                "fulfilled": 9,
                "settled": true
            }
        }]
    ])
}
