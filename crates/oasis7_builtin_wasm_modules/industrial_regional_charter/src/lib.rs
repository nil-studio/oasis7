#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.regional_charter";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "derive",
            "width": "bits64",
            "material_word": 4294967296,
            "quantity_word": 8,
            "start": 5,
            "duration": 10
        }),
        json!({
            "kind": "demand",
            "material": "gear",
            "target": 12,
            "expires": 15,
            "per_unit": 2
        }),
    );
}
