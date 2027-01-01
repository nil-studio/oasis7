#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.recipe_quote_outcome";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "downstream",
            "electricity_after": 9,
            "profile": {
                "active": true,
                "electricity_amount": 6
            }
        }),
        json!({
            "kind": "affordability",
            "next_factory_build_electricity_cost": 6,
            "can_afford_next_factory_build": true,
            "followup_transfer_reserve_electricity": 4,
            "can_afford_followup_transfer": true,
            "can_afford_build_and_transfer": false
        }),
    );
}
