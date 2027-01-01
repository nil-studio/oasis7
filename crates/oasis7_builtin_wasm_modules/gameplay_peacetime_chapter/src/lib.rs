#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "gameplay.peacetime_chapter";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "public",
            "entry": {
                "contributor_display_id": 3,
                "domain": "storm_disaster_recovery",
                "fact_tag": 4
            }
        }),
        json!({
            "kind": "append_plaque",
            "entry": {
                "contributor_display_id": 3,
                "domain": "storm_disaster_recovery",
                "fact_tag": 4
            }
        }),
    );
}
