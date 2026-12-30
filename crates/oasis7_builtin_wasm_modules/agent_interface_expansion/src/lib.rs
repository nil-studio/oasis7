#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.interface_expansion";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "expand",
            "slots": 127,
            "level": 65535
        }),
        json!({
            "kind": "expanded",
            "slots": 128,
            "level": 65535
        }),
    );
}
