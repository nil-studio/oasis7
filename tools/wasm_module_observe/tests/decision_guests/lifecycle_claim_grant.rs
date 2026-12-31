use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["module.instance_change", {
            "action": {
                "kind": "upgrade",
                "actor": "owner",
                "from": "v1",
                "module_id": "module",
                "to": "v2",
                "row": {
                    "owner_agent_id": "owner",
                    "module_id": "module",
                    "module_version": "v1"
                }
            },
            "expected": {
                "kind": "read_artifact_owner",
                "from": "v1"
            }
        }],
        ["agent.claim_admission", {
            "action": {
                "kind": "funding",
                "slot_index": 1,
                "liquid": "25000000000",
                "restricted": "0",
                "liveops": "900000000000",
                "active_grant": false,
                "preview": false
            },
            "expected": {
                "kind": "funded",
                "auto_restricted": "300000000000",
                "upfront_restricted": "300000000000",
                "upfront_liquid": "25000000000",
                "bond_restricted": "200000000000",
                "bond_liquid": "0",
                "bond_from_liveops": true
            }
        }],
        ["starter.grant_policy", {
            "action": {
                "kind": "hot_claim",
                "account": "A",
                "total": "340282366920938463463374607431768211454",
                "claim": {
                    "owner_account_id": null,
                    "claim_owner_id": "A",
                    "locked_restricted": "4"
                }
            },
            "expected": {
                "kind": "running_total",
                "total": "340282366920938463463374607431768211455"
            }
        }]
    ])
}
