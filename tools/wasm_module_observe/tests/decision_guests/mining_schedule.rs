use serde_json::{Value, json};

pub(super) fn cases() -> Value {
    json!([
        ["industrial.mining_yield", {
            "action": {
                "kind": "scale",
                "nominal": 11,
                "key": "recipe.miner.extract_copper_ore",
                "fragment": "metal"
            },
            "expected": {
                "kind": "amount",
                "amount": 15,
                "keep": true
            }
        }],
        ["industrial.recipe_plan_admission", {
            "action": {
                "kind": "durability",
                "durability_ppm": 199999,
                "effective": {
                    "kind": "effective",
                    "slots": 2
                }
            },
            "expected": {
                "kind": "read_jobs",
                "slots": 1
            }
        }],
        ["industrial.recipe_path_allocation", {
            "action": {
                "kind": "allocate",
                "path": 7,
                "available": 5,
                "remaining": 3
            },
            "expected": {
                "kind": "allocated",
                "path": 7,
                "amount": 3,
                "residual": 2,
                "remaining": 0
            }
        }],
        ["industrial.recipe_resources", {
            "action": {
                "kind": "balance",
                "route": "schedule",
                "requested": 7,
                "available": 6
            },
            "expected": {
                "kind": "short_material",
                "requested": 7,
                "available": 6
            }
        }]
    ])
}
