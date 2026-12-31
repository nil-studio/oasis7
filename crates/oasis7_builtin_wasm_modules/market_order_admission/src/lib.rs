#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "market.order_admission";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "bid",
            "bidder": "buyer",
            "offer": 8,
            "reads": [
                {
                    "artifact": true
                },
                {
                    "owner": "seller"
                },
                {
                    "unbuilt_lease": false
                },
                {
                    "balance": 5
                }
            ]
        }),
        json!({
            "kind": "insufficient",
            "requested": 8,
            "available": 5
        }),
    );
}
