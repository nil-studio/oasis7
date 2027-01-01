#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "organization.collaborative_recognition";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "row",
            "category": "storm_rescue_or_public_depot_build",
            "cursor": {
                "pass": "public",
                "total": 6,
                "index": 5,
                "corridor": 2,
                "public": 1
            }
        }),
        json!({
            "kind": "recognized",
            "tier": "t3_sector_watch"
        }),
    );
}
