#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.root_admission";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "slot",
            "profile": {
                "id": "ore",
                "version": "v1",
                "digest": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            },
            "metadata": [
                "unit",
                "spec",
                "quality",
                "custody"
            ],
            "amount": 17,
            "duplicate": false
        }),
        json!({
            "kind": "prepare_slot",
            "quantity": 17,
            "binding_revision": 1
        }),
    );
}
