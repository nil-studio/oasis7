#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "economic.contract_expiry";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "now": 9,
            "expires_at": 9,
            "status": "accepted",
            "reputation_stake": 5,
            "fulfillment_kind": "atomic_exchange"
        }),
        json!({
            "kind": "expire",
            "creator_reputation_delta": -5,
            "counterparty_reputation_delta": -2
        }),
    );
}
