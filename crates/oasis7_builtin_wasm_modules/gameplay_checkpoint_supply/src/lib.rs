#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "gameplay.checkpoint_supply";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "runway",
            "attack": 64,
            "defense": 45,
            "loss": 500,
            "upkeep": 12
        }),
        json!({
            "kind": "preview",
            "attacker_windows": 3,
            "defender_windows": 3,
            "attacker_wins": false
        }),
    );
}
