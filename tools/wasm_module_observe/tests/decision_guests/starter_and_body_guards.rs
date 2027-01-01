use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["starter.oc_claim", {
            "action": {
                "kind": "startup",
                "balance": "5",
                "supply": {
                    "total": "0",
                    "issued": "0",
                    "circulating": "0"
                }
            },
            "expected": {
                "kind": "award",
                "amount": "100000000",
                "source": null
            }
        }],
        ["agent.body_attributes", {
            "action": {
                "current": {
                    "mass_kg": 100,
                    "radius_cm": 100,
                    "thrust_limit": 100,
                    "cross_section_cm2": 100
                },
                "candidate": {
                    "mass_kg": 100,
                    "radius_cm": 100,
                    "thrust_limit": 100,
                    "cross_section_cm2": 9
                },
                "paid": 35
            },
            "expected": {
                "kind": "rate_violation",
                "field": "cross_section_cm2",
                "previous": 100,
                "next": 9,
                "factor": 10
            }
        }],
        ["starter.grant_admission", {
            "action": {
                "kind": "issue_balance",
                "policy": {
                    "kind": "validate_issue"
                },
                "terms": {
                    "issuer_id": 1,
                    "beneficiary_account_id": 2,
                    "amount": "25",
                    "issuance_reason": 3,
                    "current_epoch": 10,
                    "expires_at_epoch": 11
                }
            },
            "expected": {
                "kind": "validate_issue",
                "issuer_id": 1,
                "beneficiary_account_id": 2,
                "source_treasury_bucket_id": "restricted_starter_claim_liveops_pool",
                "amount": "25",
                "issuance_reason": 3,
                "spend_scope": "slot_1_claim_and_upkeep",
                "issued_at_epoch": 10,
                "expires_at_epoch": 11
            }
        }]
    ])
}
