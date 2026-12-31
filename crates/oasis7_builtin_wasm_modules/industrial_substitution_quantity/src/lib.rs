#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.substitution_quantity";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "rule": {
                "aggregation_domain": {
                    "id": "cycle",
                    "version": "1",
                    "digest": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                },
                "source_unit": "kg",
                "target_unit": "piece",
                "executable_target_quantum": 2,
                "ratio_numerator": 7,
                "ratio_denominator": 5,
                "rounding": "ceil",
                "residual": "retain",
                "source_loss_numerator": 1,
                "source_loss_denominator": 3
            },
            "domain": {
                "id": "cycle",
                "version": "1",
                "digest": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            },
            "domain_key": "batch-1",
            "source_unit": "kg",
            "target_unit": "piece",
            "total_target": 6
        }),
        json!({
            "kind": "plan",
            "source_required": 11,
            "source_loss": 2,
            "target_executable": 6,
            "residual_numerator": 3,
            "residual_denominator": 5,
            "unmet_target": 0
        }),
    );
}
