#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "emergency.minimum_service";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "paged_row",
            "requested": {
                "location_id": "plant",
                "region_id": "north"
            },
            "stored": {
                "location_id": "plant",
                "region_id": "south"
            },
            "beneficiary_id": "owner",
            "stored_beneficiary_id": "owner",
            "scope_conflict": false
        }),
        json!({
            "kind": "scanned",
            "scope_conflict": true,
            "probe_recipes": true
        }),
    );
}
