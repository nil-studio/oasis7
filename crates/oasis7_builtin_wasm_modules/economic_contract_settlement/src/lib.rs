#![allow(improper_ctypes_definitions)]

const MODULE_ID: &str = "economic.contract_settlement";
const VERSION: &str = "0.1.0";
mod decision;
include!("../../_templates/business_decision_v1.rs");

#[test]
fn bound_cbor_call_returns_one_private_decision() {
    use serde_json::json;
    assert_private_decision(
        json!({
            "now": 30,
            "transfer": 10,
            "tax": 2,
            "reward_creator": 2,
            "reward_counterparty": 3,
            "reads": [
                {
                    "kind": "contract",
                    "found": true,
                    "accepted": true,
                    "service": false
                },
                {
                    "kind": "operator",
                    "exists": true
                },
                {
                    "kind": "balance",
                    "party": "creator",
                    "value": 17
                },
                {
                    "kind": "compared",
                    "equal": true
                },
                {
                    "kind": "treasury",
                    "value": 8
                },
                {
                    "kind": "reputation",
                    "party": "creator",
                    "value": 10
                },
                {
                    "kind": "reputation",
                    "party": "counterparty",
                    "value": 10
                },
                {
                    "kind": "window",
                    "party": "creator",
                    "value": {
                        "started_at": 10,
                        "awarded": 4
                    }
                },
                {
                    "kind": "final_work"
                }
            ],
            "success": true
        }),
        json!({
            "kind": "settle",
            "creator": {
                "balance": 15,
                "reputation": 13,
                "window": {
                    "started_at": 30,
                    "awarded": 5
                }
            },
            "counterparty": {
                "balance": null,
                "reputation": null,
                "window": null
            },
            "treasury": 10,
            "pair_settled_at": 30
        }),
    );
}
