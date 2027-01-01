#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.service_badges";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "settle",
            "state": {
                "founder": null,
                "radiation": 2,
                "clutch": 0,
                "streak": 3,
                "best": 3
            },
            "fact": {
                "kind": "courier",
                "transit_loss": 0
            },
            "high_radiation": true,
            "electricity": 15,
            "threshold": 0
        }),
        json!({
            "kind": "updated",
            "state": {
                "founder": null,
                "radiation": 3,
                "clutch": 1,
                "streak": 4,
                "best": 4
            }
        }),
    );
}
