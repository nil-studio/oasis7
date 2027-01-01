#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.order_delivery";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "funding",
            "liquid": "1",
            "reserved": "650000000000",
            "slot": 3,
            "activation": "200000000000",
            "bond": "400000000000",
            "upkeep": "50000000000",
            "epoch": 5
        }),
        json!({
            "kind": "prepare_manufactured",
            "contract_version": 1,
            "slot": 3,
            "funded_liquid": "650000000001",
            "upfront_liquid": "650000000000",
            "bond_liquid": "400000000000",
            "auto_restricted": "0",
            "upfront_restricted": "0",
            "bond_restricted": "0",
            "claimed_at_epoch": 5,
            "upkeep_paid_through_epoch": 5
        }),
    );
}
