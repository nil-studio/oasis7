#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "power.market_quote";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "resolve",
            "requested": 6,
            "quoted": 4,
            "dynamic": true,
            "band_bps": 2500
        }),
        json!({
            "kind": "out_of_band",
            "requested": 6,
            "quoted": 4,
            "band_bps": 2500,
            "deviation_bps": "5000"
        }),
    );
}
