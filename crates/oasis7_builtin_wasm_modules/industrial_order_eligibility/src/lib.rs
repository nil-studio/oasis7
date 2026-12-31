#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.order_eligibility";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "authorized_agent",
            "purpose": "order",
            "owner": "agent-a",
            "id": "agent-a"
        }),
        json!({
            "kind": "read_order_factory"
        }),
    );
}
