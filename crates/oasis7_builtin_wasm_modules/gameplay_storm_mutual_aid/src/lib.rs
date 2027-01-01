#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "gameplay.storm_mutual_aid";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "share",
            "pot": "100",
            "total": "180",
            "amount": "60",
            "ordinal": 0,
            "distributed": "0"
        }),
        json!({
            "kind": "floor",
            "amount": "33",
            "distributed": "33",
            "rank": [
                "340282366920938463463374607431768211395",
                0
            ]
        }),
    );
}
