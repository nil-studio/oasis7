#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "organization.activity_registration";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "agreement",
            "actor": 1,
            "contract": 2,
            "now": 60,
            "latest": {
                "id": 2,
                "creator": 1,
                "counterparty": 7,
                "atomic_exchange": true,
                "accepted": true,
                "expires": 60,
                "settlement": 1,
                "stake": 0
            }
        }),
        json!({
            "kind": "hash_terms"
        }),
    );
}
