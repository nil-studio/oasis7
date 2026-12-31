#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.task_admission";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "row",
            "pass": "publish_with_staged",
            "index": 2,
            "selected": 0,
            "in_scope": true
        }),
        json!({
            "kind": "reject",
            "reason": "ambiguous canonical task control"
        }),
    );
}
