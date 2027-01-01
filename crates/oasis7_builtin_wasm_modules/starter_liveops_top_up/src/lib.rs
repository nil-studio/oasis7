#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "starter.liveops_top_up";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "balances",
            "terms": {
                "controller": 1,
                "top_up_id": 2,
                "amount": "5",
                "epoch": 3
            },
            "source": "8",
            "target": "9"
        }),
        json!({
            "kind": "prepare",
            "terms": {
                "controller": 1,
                "top_up_id": 2,
                "amount": "5",
                "epoch": 3
            },
            "source": "ecosystem_pool",
            "source_after": "3",
            "target": "restricted_starter_claim_liveops_pool",
            "target_after": "14"
        }),
    );
}
