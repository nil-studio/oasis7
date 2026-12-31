#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "data.permission";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "op": "revoke",
            "owner": "owner",
            "grantee": "peer",
            "exists": [
                true,
                true
            ],
            "comparison_paid": true
        }),
        json!({
            "kind": "revoke"
        }),
    );
}
