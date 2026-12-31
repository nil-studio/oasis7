#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "currency.policy_schedule";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "now": 4,
            "proposal_id": 9,
            "proposal": "approved",
            "symbol": "OC",
            "decimals": 9,
            "initial_supply": "100",
            "max_supply": "200",
            "min_rate_bps": 200,
            "max_rate_bps": 800,
            "base_rate_bps": 400,
            "target_stake_ratio_bps": 6000,
            "stake_feedback_gain_bps": 1000,
            "epochs_per_year": 365,
            "split_bps": [
                6000,
                2000,
                1500,
                500
            ],
            "burn_bps": [
                3000,
                5000,
                2000
            ],
            "reads": [
                {
                    "kind": "initial",
                    "amount": "100"
                },
                {
                    "kind": "total",
                    "amount": "150"
                },
                {
                    "kind": "genesis",
                    "exists": true
                },
                {
                    "kind": "circulating",
                    "amount": "120"
                },
                {
                    "kind": "issued",
                    "epoch": 4,
                    "exists": true
                },
                {
                    "kind": "issued",
                    "epoch": 5,
                    "exists": false
                }
            ]
        }),
        json!({
            "kind": "project",
            "epoch": 5,
            "total_supply": "150",
            "circulating_supply": "120"
        }),
    );
}
