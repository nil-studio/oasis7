#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "emergency.supply_publication";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "terms",
            "proposed_source": 5,
            "stored_source": 5,
            "owner_source": 5,
            "contract_time": 100,
            "now": 700,
            "actor": 7,
            "operator": 9,
            "beneficiary": 7
        }),
        json!({
            "kind": "verify_owner"
        }),
    );
}
