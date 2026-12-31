#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "module.instance_change";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "upgrade",
            "actor": "owner",
            "from": "v1",
            "module_id": "module",
            "to": "v2",
            "row": {
                "owner_agent_id": "owner",
                "module_id": "module",
                "module_version": "v1"
            }
        }),
        json!({
            "kind": "read_artifact_owner",
            "from": "v1"
        }),
    );
}
