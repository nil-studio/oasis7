#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "gameplay.frontier_window";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "step",
            "allowed": "micro_depot_anchor",
            "requested": "micro_depot_anchor",
            "now": 600
        }),
        json!({
            "kind": "consumed",
            "executed_step": "micro_depot_anchor",
            "consumed_at_tick": 600,
            "tenure_or_sovereignty_granted": false,
            "public_baseline_published": true
        }),
    );
}
