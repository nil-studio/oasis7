use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["logistics.route_feasibility", {
            "action": {
                "kind": "capacity",
                "path": "explicit",
                "available": false,
                "auto": true,
                "last": true
            },
            "expected": {
                "kind": "begin_search",
                "reroute_count": 1
            }
        }],
        ["power.market_quote", {
            "action": {
                "kind": "resolve",
                "requested": 6,
                "quoted": 4,
                "dynamic": true,
                "band_bps": 2500
            },
            "expected": {
                "kind": "out_of_band",
                "requested": 6,
                "quoted": 4,
                "band_bps": 2500,
                "deviation_bps": "5000"
            }
        }],
        ["agent.dilemma_selection", {
            "action": {
                "kind": "factory",
                "agent": 1,
                "builder": 1,
                "status": "running",
                "durability": 200000,
                "blocker": null
            },
            "expected": {
                "kind": "read_factory_progress",
                "priority": "output_container_or_durability_blocked",
                "trigger": {
                    "kind": "durability_exhausted"
                },
                "observed": 200000,
                "threshold": 200000
            }
        }]
    ])
}
