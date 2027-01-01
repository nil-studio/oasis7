#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.site_wear";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "page",
            "now": 5,
            "site": {
                "material": "metal",
                "chunk": [
                    -1,
                    0,
                    4
                ]
            },
            "remaining": 1,
            "peak_bps": 10000,
            "rows": [
                {
                    "chunk": [
                        -1,
                        0,
                        4
                    ],
                    "status": "forecast",
                    "forecast_tick": 3,
                    "active_from_tick": 5,
                    "active_until_tick": 8,
                    "ambient_wear_multiplier_bps": 12500
                }
            ]
        }),
        json!({
            "kind": "wear",
            "site_wear_bps": 37500
        }),
    );
}
