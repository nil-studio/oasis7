#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "economic.contract_admission";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "balance": {
                "transfer": 120,
                "stake": 6,
                "rate": {
                    "electricity": {
                        "tax_bps": 9500,
                        "fee_bps": 800
                    }
                },
                "available": 240
            }
        }),
        json!({
            "kind": "read_creator_window",
            "tax": 120,
            "base": 6
        }),
    );
}
