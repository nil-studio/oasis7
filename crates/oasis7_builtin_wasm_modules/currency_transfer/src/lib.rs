#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "currency.transfer";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "supply_read",
            "supply": {
                "circulating": "70",
                "total": "90",
                "total_burned": "1"
            },
            "fees": {
                "fee_paid": "7",
                "fee_burned": "5",
                "fee_treasury": "2"
            }
        }),
        json!({
            "kind": "read_gas_treasury",
            "supply": {
                "circulating": "63",
                "total": "85",
                "total_burned": "6"
            }
        }),
    );
}
