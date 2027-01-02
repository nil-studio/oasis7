#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.provider_dispatch";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "finish",
            "key": 7,
            "retry": 1,
            "attempt": 3,
            "highest": 2,
            "tick": 9
        }),
        json!({
            "kind": "append",
            "event_kind": "RequestDispatched",
            "provider_invocation_key": 7,
            "retry_seq": 1,
            "transport_attempt": 3,
            "logical_tick": 9,
            "status": "waiting_provider"
        }),
    );
}
