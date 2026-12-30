#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "currency.treasury_distribution";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "has_genesis": true,
            "proposal_id": 3,
            "proposal": "approved",
            "distribution_id": " batch ",
            "bucket_id": " security_reserve ",
            "distributions": [
                {
                    "account_id": " x ",
                    "amount": "18446744073709551616"
                }
            ],
            "reads": [
                {
                    "distributed": false
                },
                {
                    "balance": "18446744073709551616"
                }
            ]
        }),
        json!({
            "kind": "distribute",
            "distribution_id": "batch",
            "bucket_id": "security_reserve",
            "total": "18446744073709551616",
            "distributions": [
                {
                    "account_id": "x",
                    "amount": "18446744073709551616"
                }
            ]
        }),
    );
}
