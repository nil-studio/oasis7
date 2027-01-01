#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.order_recovery";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "lifecycle",
            "phase": "disposed",
            "started": false,
            "work": 0,
            "produced": false,
            "delivered": false,
            "pending": false,
            "confirmed_at": 8,
            "refunded_at": 7
        }),
        json!({
            "kind": "refund_incomplete"
        }),
    );
}
