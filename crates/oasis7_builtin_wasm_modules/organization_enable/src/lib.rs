#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "organization.enable";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "shares",
            "members": [
                8,
                1
            ],
            "shares": [
                [
                    8,
                    6000
                ],
                [
                    1,
                    4000
                ]
            ]
        }),
        json!({
            "kind": "build_roster"
        }),
    );
}
