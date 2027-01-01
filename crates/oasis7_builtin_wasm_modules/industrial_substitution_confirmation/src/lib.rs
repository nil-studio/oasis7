#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.substitution_confirmation";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "outcomes",
            "count": 3,
            "rows": [
                {
                    "kind": "ready",
                    "key": 7,
                    "recheck": 22
                },
                {
                    "kind": "blocked",
                    "diagnostic": 9
                },
                {
                    "kind": "ready",
                    "key": 2,
                    "recheck": 15
                }
            ]
        }),
        json!({
            "kind": "read_profile",
            "candidates": [
                7,
                2
            ],
            "blocker": 9,
            "missing_authority": false,
            "next_recheck": 15
        }),
    );
}
