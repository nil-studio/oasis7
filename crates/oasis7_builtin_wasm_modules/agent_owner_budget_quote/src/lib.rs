#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.owner_budget_quote";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "derive",
            "quoted": [
                5,
                6,
                7
            ],
            "remaining": [
                5,
                2,
                1
            ],
            "payer": true,
            "upstream": false,
            "detail": true,
            "tick": 9,
            "until": 12
        }),
        json!({
            "quoted": [
                5,
                6,
                7
            ],
            "remaining": [
                5,
                2,
                1
            ],
            "shortfalls": [
                0,
                4,
                6
            ],
            "status": "insufficient",
            "reason": "resource_electricity_and_data_insufficient",
            "detail": true,
            "until": 12
        }),
    );
}
