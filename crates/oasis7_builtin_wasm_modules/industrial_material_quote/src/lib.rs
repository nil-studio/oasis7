#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.material_quote";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "quote",
            "requested_amount": 3,
            "local_available_amount": 2,
            "transit_loss_bps": 10,
            "governance_tax_bps": 20
        }),
        json!({
            "kind": "quote",
            "local_deficit_amount": 1,
            "effective_cost_index_ppm": 1336300
        }),
    );
}
