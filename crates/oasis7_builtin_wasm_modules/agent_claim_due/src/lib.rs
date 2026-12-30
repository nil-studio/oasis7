#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.claim_due";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "epoch": 9,
            "forced_idle_reclaim_epochs": 10,
            "grace_deadline_epoch": null,
            "grace_epochs": 4,
            "idle_warning_epochs": 8,
            "phase": "due",
            "read": "unread",
            "release_ready_at_epoch": null,
            "upkeep_paid_through_epoch": 5,
            "upkeep_per_epoch": "100000000000000000000",
            "warning_emitted": false
        }),
        json!({
            "kind": "read_funding",
            "amount": "400000000000000000000"
        }),
    );
}
