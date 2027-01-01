#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.lot_admission";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "inventory",
            "actor": 1,
            "material": 2,
            "unit": 3,
            "quantity": 2,
            "capacity": 10,
            "count": 3,
            "cursor": 1,
            "total": 4,
            "rows": [
                {
                    "owner": 1,
                    "material": 2,
                    "unit": 3,
                    "remaining": 4
                },
                {
                    "owner": 1,
                    "material": 2,
                    "unit": 4,
                    "remaining": 30
                }
            ]
        }),
        json!({
            "kind": "check_provenance"
        }),
    );
}
