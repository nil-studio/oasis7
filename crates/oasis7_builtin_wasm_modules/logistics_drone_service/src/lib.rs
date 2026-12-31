#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "logistics.drone_service";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "slot",
            "slot": {
                "outer_key": 7,
                "item": "logistics_drone",
                "active": true,
                "units": 1,
                "owner": 1,
                "target": {
                    "kind": "agent",
                    "id": 1
                }
            },
            "requester": 1,
            "source": {
                "kind": "world"
            },
            "legacy": null,
            "probe": {
                "kind": "start"
            },
            "wear": true
        }),
        json!({
            "kind": "debit",
            "outer_key": 7,
            "remaining": 0,
            "retired": true
        }),
    );
}
