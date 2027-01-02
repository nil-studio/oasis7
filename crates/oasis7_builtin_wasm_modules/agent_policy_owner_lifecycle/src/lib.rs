#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.policy_owner_lifecycle";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "apply",
            "command": {
                "kind": "create",
                "grant": {
                    "id": 4,
                    "revision": 2
                },
                "guardrails": {
                    "electricity_floor": 3,
                    "max_batch_per_job": 2,
                    "max_transit_loss_bps": 50,
                    "min_durability_ppm": 100
                },
                "cap": 12
            },
            "current": null,
            "tick": 8,
            "seq": 9
        }),
        json!({
            "kind": "validate_grant",
            "next": {
                "grant": {
                    "id": 4,
                    "revision": 2
                },
                "change": {
                    "kind": "create",
                    "guardrails": {
                        "electricity_floor": 3,
                        "max_batch_per_job": 2,
                        "max_transit_loss_bps": 50,
                        "min_durability_ppm": 100
                    },
                    "cap": 12
                }
            }
        }),
    );
}
