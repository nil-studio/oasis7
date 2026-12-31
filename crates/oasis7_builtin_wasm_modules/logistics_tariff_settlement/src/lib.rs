#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "logistics.tariff_settlement";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "share",
            "remaining": 3,
            "accrued": 24
        }),
        json!({
            "kind": "read_owner",
            "credit": 3,
            "remaining": 0
        }),
    );
}
