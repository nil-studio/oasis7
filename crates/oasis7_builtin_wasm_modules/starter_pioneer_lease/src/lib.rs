#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "starter.pioneer_lease";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "mode": "reclaim",
            "reclaimed": false,
            "lease_until_tick": 5,
            "now": 6,
            "reads": [false, false]
        }),
        json!({"kind": "read_pending"}),
    );
}
