#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.progression_stage";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "stage",
            "stable": true,
            "completed_jobs": 5,
            "completed_material_transits": 3,
            "electricity_tax_bps": 0,
            "data_tax_bps": 1,
            "refresh": {
                "current": "scale_out",
                "now": 42
            }
        }),
        json!({
            "kind": "stage",
            "stage": "governance",
            "updated_at": 42
        }),
    );
}
