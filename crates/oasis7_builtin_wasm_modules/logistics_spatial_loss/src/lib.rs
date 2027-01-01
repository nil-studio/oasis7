#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "logistics.spatial_loss";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "row",
            "fold": {
                "multiplier": 16000,
                "surcharge": 75
            },
            "effective": {
                "route_loss_multiplier_bps": 12000,
                "route_loss_surcharge_bps_per_km": 25,
                "power_attenuation_bps": 1500,
                "ambient_wear_multiplier_bps": 12500
            },
            "probe": {
                "kind": "chunk",
                "anchor": [
                    -1,
                    2,
                    3
                ],
                "endpoint": [
                    -1,
                    2,
                    3
                ]
            }
        }),
        json!({
            "kind": "next_row",
            "fold": {
                "multiplier": 16000,
                "surcharge": 100
            }
        }),
    );
}
