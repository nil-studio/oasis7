#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.order_visibility";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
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
        }),
        json!({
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
        }),
    );
}
