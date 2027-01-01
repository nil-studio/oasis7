#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "currency.treasury_funding";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "settle",
            "request": {
                "funder": 7,
                "bucket": "ecosystem_pool",
                "amount": "10",
                "fees": {
                    "fee_paid": "3",
                    "fee_burned": "1",
                    "fee_treasury": "2"
                },
                "account": {
                    "account_id": 7,
                    "liquid": "30"
                },
                "supply": {
                    "circulating": "100",
                    "total": "120",
                    "burned": "8"
                },
                "target": {
                    "kind": "read",
                    "prior": "20"
                },
                "gas": {
                    "kind": "read",
                    "prior": "5"
                }
            }
        }),
        json!({
            "kind": "preview",
            "liquid": "17",
            "circulating": "87",
            "total": "119",
            "burned": "9",
            "target": "30",
            "gas": "7"
        }),
    );
}
