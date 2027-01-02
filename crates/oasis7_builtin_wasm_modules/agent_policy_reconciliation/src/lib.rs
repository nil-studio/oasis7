#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.policy_reconciliation";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "resolve",
            "request": 9,
            "last": {
                "request": 9,
                "disposition": "outcome_unknown",
                "planned": 7
            },
            "evidence": {
                "lookup": {
                    "commit": 3,
                    "status": "other",
                    "staged": false
                },
                "receipt": {
                    "commit": 3,
                    "receipt": 21,
                    "disposition": "applied",
                    "reason": null
                }
            },
            "reasons": [
                31,
                32,
                33
            ]
        }),
        json!({
            "kind": "settle",
            "authority": {
                "receipt": 21,
                "disposition": "applied"
            },
            "outcome": {
                "kind": "applied",
                "receipt": 21,
                "delta": 7
            }
        }),
    );
}
