#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "logistics.route_feasibility";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "capacity",
            "path": "explicit",
            "available": false,
            "auto": true,
            "last": true
        }),
        json!({
            "kind": "begin_search",
            "reroute_count": 1
        }),
    );
}
