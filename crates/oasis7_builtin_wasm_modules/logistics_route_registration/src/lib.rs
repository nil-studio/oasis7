#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "logistics.route_registration";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "terms",
            "raw_kind": "　ÄORE  Fe ",
            "distance_km": 10000,
            "capacity_units": 1,
            "tariff_electricity_per_unit": 0
        }),
        json!({
            "kind": "hash_route",
            "normalized_kind": "Äore  fe"
        }),
    );
}
