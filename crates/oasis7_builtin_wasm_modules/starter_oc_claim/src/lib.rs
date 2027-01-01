#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "starter.oc_claim";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "startup",
            "balance": "5",
            "supply": {
                "total": "0",
                "issued": "0",
                "circulating": "0"
            }
        }),
        json!({
            "kind": "award",
            "amount": "100000000",
            "source": null
        }),
    );
}
