#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.job_termination";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "world": 1,
            "reference_world": 1,
            "reference": 2,
            "actor": 3,
            "binding": 4,
            "root": {
                "reference": 2,
                "owner": 3,
                "binding": 4,
                "first_sink": true,
                "allows_termination": true,
                "started": 7,
                "factory": 8,
                "recipe": 9,
                "batches": 10
            },
            "reads": [
                {
                    "kind": "pending",
                    "job_id": 7,
                    "job": {
                        "reference": 2,
                        "requester": 3,
                        "factory": 8,
                        "recipe": 9,
                        "batches": 10
                    }
                },
                {
                    "kind": "disposition",
                    "reference": 2,
                    "present": false
                }
            ]
        }),
        json!({
            "kind": "prepare_termination",
            "job_id": 7,
            "blocker_kind": "industrial_termination",
            "effect_role": "production_termination"
        }),
    );
}
