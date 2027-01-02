#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "power.owner_energy_loop";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "finish",
            "totals": {
                "plants": 1,
                "stalled": 1,
                "miners": 1,
                "gross": 18,
                "demand": 5
            }
        }),
        json!({
            "kind": "projection",
            "totals": {
                "plants": 1,
                "stalled": 1,
                "miners": 1,
                "gross": 18,
                "demand": 5
            },
            "net_electricity_per_tick": 13,
            "positive_net_self_sustaining": true
        }),
    );
}
