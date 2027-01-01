#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "logistics.transfer_quote_outcome";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "project",
            "facts": {
                "route": "suspended",
                "amount": 20,
                "source": 19,
                "destination": 3,
                "raw_loss": 1,
                "raw_received": 19,
                "target_stack_fits": false,
                "inflight_available": false,
                "path_available": false,
                "electricity": 39,
                "tariff": 40,
                "direct_colocated": false,
                "distance_km": 100,
                "now": 7,
                "ticks_until_arrival": 1
            }
        }),
        json!({
            "kind": "quote",
            "submission_feasible": false,
            "sent_amount": 0,
            "expected_loss_amount": 0,
            "expected_received_amount": 0,
            "source_amount_after": 19,
            "destination_expected_amount_after": 3,
            "ready_at": 9,
            "recommendation": "route_unavailable",
            "conditional": true
        }),
    );
}
