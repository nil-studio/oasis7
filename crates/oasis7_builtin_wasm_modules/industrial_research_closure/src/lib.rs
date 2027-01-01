#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "industrial.research_closure";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "kind": "close",
            "expired": false,
            "allocated": false,
            "completed": [
                true,
                null,
                null,
                true,
                null,
                null,
                null,
                null
            ],
            "template": "duo_lead_support7000_3000",
            "now": 19,
            "operational": {
                "transitions": 18,
                "balance": [
                    18540,
                    144
                ]
            },
            "closure": {
                "transitions": 32,
                "balance": [
                    32960,
                    256
                ]
            }
        }),
        json!({
            "kind": "read_payer",
            "epoch": 1,
            "operational_steps": 2,
            "closure_steps": 15,
            "operational_refund": [
                16480,
                128
            ],
            "closure_refund": [
                17510,
                136
            ],
            "refund": [
                33990,
                264
            ],
            "blocked": null,
            "allocation": {
                "shares_bps": [
                    7000,
                    3000
                ],
                "rights_revision": 1,
                "handoff_ready_at_tick": 19,
                "handoff_ready": true,
                "jury_panel_locked": false
            }
        }),
    );
}
