use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["logistics.corridor_delivery", {
            "action": {
                "kind": "units",
                "tick": 7,
                "arrived": 7,
                "used": 2,
                "units": 5
            },
            "expected": {
                "kind": "settle_evidence",
                "tick": 7,
                "next_used": 7
            }
        }],
        ["organization.collaborative_recognition", {
            "action": {
                "kind": "row",
                "category": "storm_rescue_or_public_depot_build",
                "cursor": {
                    "pass": "public",
                    "total": 6,
                    "index": 5,
                    "corridor": 2,
                    "public": 1
                }
            },
            "expected": {
                "kind": "recognized",
                "tier": "t3_sector_watch"
            }
        }],
        ["gameplay.peacetime_chapter", {
            "action": {
                "kind": "public",
                "entry": {
                    "contributor_display_id": 3,
                    "domain": "storm_disaster_recovery",
                    "fact_tag": 4
                }
            },
            "expected": {
                "kind": "append_plaque",
                "entry": {
                    "contributor_display_id": 3,
                    "domain": "storm_disaster_recovery",
                    "fact_tag": 4
                }
            }
        }]
    ])
}
