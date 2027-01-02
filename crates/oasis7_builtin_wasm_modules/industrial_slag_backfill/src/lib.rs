#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.slag_backfill";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "quote",
            "base": 5,
            "requested": 2
        }),
        json!({
            "kind": "read_quote_agent",
            "cost": {
                "base": 5,
                "offset": 2,
                "slag": 8,
                "net": 3
            }
        }),
    );
}
