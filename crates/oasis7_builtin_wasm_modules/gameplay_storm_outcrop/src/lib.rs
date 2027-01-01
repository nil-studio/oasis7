#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "gameplay.storm_outcrop";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "derive",
            "status": "resolved",
            "crisis": "c:7",
            "site": " s ",
            "severity": 3,
            "resolved": 20,
            "ttl": 15,
            "prefix": [
                4,
                20
            ]
        }),
        json!({
            "kind": "check_index",
            "outcrop_id": "outcrop:c:7:s",
            "site": "s",
            "material": "copper_ore",
            "quantity": 90,
            "available": 20,
            "expires": 35,
            "claimed": false
        }),
    );
}
