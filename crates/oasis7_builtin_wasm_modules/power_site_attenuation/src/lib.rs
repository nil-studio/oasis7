#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "power.site_attenuation";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "page",
            "gross": 101,
            "now": 7,
            "site": [
                -1,
                0,
                3
            ],
            "remaining": 1,
            "peak_bps": 0,
            "rows": [
                {
                    "chunk": [
                        -1,
                        0,
                        3
                    ],
                    "status": "forecast",
                    "forecast_tick": 5,
                    "active_from_tick": 7,
                    "active_until_tick": 9,
                    "power_attenuation_bps": 2500
                }
            ]
        }),
        json!({
            "kind": "output",
            "amount": 75
        }),
    );
}
