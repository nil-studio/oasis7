#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.wake_conditions";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "evaluate",
            "row": {
                "index": 0,
                "total": 1
            },
            "prior": "ready",
            "check": {
                "kind": "predicate",
                "op": "gte",
                "fallback": false,
                "expected": {
                    "kind": "signed",
                    "n": 4
                },
                "actual": {
                    "kind": "signed",
                    "n": 4
                }
            }
        }),
        json!({
            "kind": "verdict",
            "status": "ready",
            "reason": "condition_met"
        }),
    );
}
