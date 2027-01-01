#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.substitution_candidate";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "plan",
            "material": 6,
            "remaining": 8,
            "source_required": 8,
            "baseline": 1,
            "impacts": 2
        }),
        json!({
            "kind": "read_ledger",
            "candidate": "profile_substitute",
            "native_source_quantity": null,
            "source_material_kind": 6,
            "causal_equivalent": false,
            "conversion_required": true,
            "source_remaining": 8
        }),
    );
}
