#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "market.book_transition";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "page",
            "start": 2,
            "cursor": {
                "target": {
                    "party": "buyer",
                    "order": 7
                },
                "length": 5,
                "next": 2,
                "removed": 1
            },
            "replies": [
                {
                    "kind": "cancel"
                },
                {
                    "kind": "next_bid"
                },
                {
                    "kind": "cancel"
                }
            ]
        }),
        json!({
            "kind": "complete",
            "listing": "clear",
            "bids": "retain_survivors",
            "remove": [
                2,
                4
            ]
        }),
    );
}
