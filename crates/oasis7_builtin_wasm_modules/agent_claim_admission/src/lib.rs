#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.claim_admission";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "funding",
            "slot_index": 1,
            "liquid": "25000000000",
            "restricted": "0",
            "liveops": "900000000000",
            "active_grant": false,
            "preview": false
        }),
        json!({
            "kind": "funded",
            "auto_restricted": "300000000000",
            "upfront_restricted": "300000000000",
            "upfront_liquid": "25000000000",
            "bond_restricted": "200000000000",
            "bond_liquid": "0",
            "bond_from_liveops": true
        }),
    );
}
