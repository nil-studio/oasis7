#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.policy_selection";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "row",
            "scope": {
                "object": 7,
                "action": "WorldRule",
                "recipe": null
            },
            "first": 4,
            "ambiguous": false,
            "policy": {
                "id": 5,
                "status": "paused_by_owner",
                "object": 7,
                "allowed": [
                    "ScheduleRecipe",
                    "WorldRule"
                ],
                "recipe": 9
            }
        }),
        json!({
            "kind": "next",
            "first": 4,
            "ambiguous": true
        }),
    );
}
