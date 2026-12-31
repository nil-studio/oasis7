#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "agent.standing_policy";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "settled": 4,
            "reserved": 3,
            "cap": 10,
            "planned": 3,
            "min_quantum": 1,
            "input_sufficient": true,
            "limit": 8,
            "spent": 6,
            "quoted": 2,
            "batches": 2,
            "max_batches": 2,
            "electricity": 9,
            "cost": 4,
            "floor": 5,
            "loss_bps": 7,
            "max_loss_bps": 7,
            "durability_ppm": 6,
            "min_durability_ppm": 6
        }),
        json!({
            "kind": "admit",
            "next_reserved": 6
        }),
    );
}
