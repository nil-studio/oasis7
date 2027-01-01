#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.substitution_execution";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "source",
            "remaining": 9,
            "required": 6,
            "target": 4
        }),
        json!({
            "kind": "import_escrow_lot",
            "source_remaining": 3,
            "quantity": 4
        }),
    );
}
