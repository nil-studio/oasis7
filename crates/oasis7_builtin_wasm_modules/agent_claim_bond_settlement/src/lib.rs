#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.claim_bond_settlement";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "reclaim",
            "bond": {
                "locked": "101",
                "restricted": "40",
                "liquid": "61"
            },
            "arrears": "13",
            "penalty_bps": 2000
        }),
        json!({
            "kind": "settlement",
            "collected": "13",
            "penalty": "17",
            "refunded": "71",
            "restricted": "10",
            "liquid": "61"
        }),
    );
}
