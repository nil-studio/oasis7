#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "gameplay.war_quote";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "finish",
            "intensity": 2,
            "attackers": {
                "members": 2,
                "reputation": 0
            },
            "defenders": {
                "members": 2,
                "reputation": 29
            },
            "now": 11,
            "latest": null,
            "pending": false,
            "affordable": true,
            "runway": null
        }),
        json!({
            "kind": "projection",
            "path": "core_fallback",
            "attack": 22,
            "defense": 22,
            "margin": 0,
            "minimum": 2,
            "duration": 10,
            "status": "none",
            "blocked_until": 21,
            "attacker_wins": true,
            "outcome": "aggressor_wins",
            "risk": "resource_and_reputation_change",
            "alternative": "negotiate",
            "recommended": "declare_war"
        }),
    );
}
