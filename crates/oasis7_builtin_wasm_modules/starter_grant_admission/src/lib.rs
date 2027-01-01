#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "starter.grant_admission";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "issue_balance",
            "policy": {
                "kind": "validate_issue"
            },
            "terms": {
                "issuer_id": 1,
                "beneficiary_account_id": 2,
                "amount": "25",
                "issuance_reason": 3,
                "current_epoch": 10,
                "expires_at_epoch": 11
            }
        }),
        json!({
            "kind": "validate_issue",
            "issuer_id": 1,
            "beneficiary_account_id": 2,
            "source_treasury_bucket_id": "restricted_starter_claim_liveops_pool",
            "amount": "25",
            "issuance_reason": 3,
            "spend_scope": "slot_1_claim_and_upkeep",
            "issued_at_epoch": 10,
            "expires_at_epoch": 11
        }),
    );
}
