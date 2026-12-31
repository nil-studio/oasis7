#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.build_progression";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "receipt",
            "target": {
                "kind": "builder",
                "factory_id": "parcel",
                "recipe_id": "recipe"
            },
            "ledger": "site:a",
            "row": {
                "factory_id": "parcel",
                "recipe_id": "recipe",
                "output_ledger": "site:a",
                "accepted_batches": 1
            }
        }),
        json!({
            "kind": "read_produce"
        }),
    );
}
