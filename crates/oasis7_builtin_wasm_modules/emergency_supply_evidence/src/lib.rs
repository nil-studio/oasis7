#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "emergency.supply_evidence";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "end",
            "index": 0,
            "total": [
                100,
                0,
                0
            ],
            "missing": [
                30,
                0,
                0
            ],
            "controllers": 10,
            "affected": 3,
            "places": 2,
            "recovered": true,
            "require_shortage": true
        }),
        json!({
            "kind": "next_window",
            "recovered": false
        }),
    );
}
