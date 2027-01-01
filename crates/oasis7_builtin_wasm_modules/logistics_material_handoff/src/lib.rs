#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "logistics.material_handoff";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "locations",
            "source": {
                "location": 1,
                "site": 2,
                "owner": 4
            },
            "target": {
                "location": 1,
                "site": 3,
                "owner": 5
            }
        }),
        json!({
            "kind": "direct",
            "location": 1,
            "source_site": 2,
            "target_site": 3,
            "effective_owner": 4,
            "quote_target": 3
        }),
    );
}
