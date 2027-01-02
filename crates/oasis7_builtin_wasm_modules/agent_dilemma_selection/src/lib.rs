#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.dilemma_selection";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "factory",
            "agent": 1,
            "builder": 1,
            "status": "running",
            "durability": 200000,
            "blocker": null
        }),
        json!({
            "kind": "read_factory_progress",
            "priority": "output_container_or_durability_blocked",
            "trigger": {
                "kind": "durability_exhausted"
            },
            "observed": 200000,
            "threshold": 200000
        }),
    );
}
