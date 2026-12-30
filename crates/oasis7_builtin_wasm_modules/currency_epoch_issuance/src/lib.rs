#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "currency.epoch_issuance";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "mode": {
                "kind": "issue",
                "staking_reward_bps": 2500,
                "node_service_reward_bps": 2500,
                "ecosystem_pool_bps": 2500,
                "security_reserve_bps": 2500
            },
            "circulating_supply": "10100",
            "total_supply": "10100",
            "max_supply": null,
            "actual_stake_ratio_bps": 5000,
            "target_stake_ratio_bps": 5000,
            "stake_feedback_gain_bps": 50,
            "base_rate_bps": 100,
            "min_rate_bps": 0,
            "max_rate_bps": 200,
            "epochs_per_year": 1
        }),
        json!({
            "kind": "issue",
            "rate_bps": 100,
            "issued": "101",
            "staking": "25",
            "node_service": "25",
            "ecosystem": "25",
            "security_reserve": "26"
        }),
    );
}
