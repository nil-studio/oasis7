#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "logistics.resource_transfer_admission";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "entry": "emit_resource_transfer",
            "resource": "data",
            "amount": 7,
            "reads": [
                {
                    "kind": "sender",
                    "found": true
                },
                {
                    "kind": "receiver",
                    "found": true
                },
                {
                    "kind": "lease",
                    "escrow": false
                },
                {
                    "kind": "distance",
                    "cm": 0
                },
                {
                    "kind": "identity",
                    "from": 1,
                    "to": 2
                },
                {
                    "kind": "grant",
                    "granted": true
                },
                {
                    "kind": "balance",
                    "available": 7
                }
            ]
        }),
        json!({
            "kind": "accepted",
            "same": false,
            "available": 7
        }),
    );
}
