#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.product_acceptance";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "attempt",
            "actor": 1,
            "stack": 2,
            "receipt_module": null,
            "attempt": {
                "actor": 1,
                "stack": 2,
                "module": 3
            }
        }),
        json!({
            "kind": "interrupted",
            "module": 3
        }),
    );
}
