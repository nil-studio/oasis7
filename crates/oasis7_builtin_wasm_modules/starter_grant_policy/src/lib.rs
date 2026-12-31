#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "starter.grant_policy";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "hot_claim",
            "account": "A",
            "total": "340282366920938463463374607431768211454",
            "claim": {
                "owner_account_id": null,
                "claim_owner_id": "A",
                "locked_restricted": "4"
            }
        }),
        json!({
            "kind": "running_total",
            "total": "340282366920938463463374607431768211455"
        }),
    );
}
