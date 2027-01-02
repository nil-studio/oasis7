#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.harvest_summary";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "first",
            "row": {
                "ordinal": 0,
                "card": {
                    "priority": "prior_outcome_unknown",
                    "cut": 14,
                    "target": 7
                }
            }
        }),
        json!({
            "kind": "order",
            "display_priority": "deferred_behind_safety_reconciliation"
        }),
    );
}
