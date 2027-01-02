//! Independent private planner fixtures on a Metal site. The host binds
//! original keys, pays reads and pins the reviewed product validator tuples.
//! Synthetic plans exercise admission only, without scheduling a recipe.
use super::{PLAN, REVEAL, SLOTS, YIELD};
use serde_json::{Value, json};

pub(super) fn check(mut call: impl FnMut(&str, Value) -> Value) {
    let mut calls = 0;
    macro_rules! step {
        ($id:ident, $kind:expr, $action:tt) => {{
            let result = call($id, json!($action));
            assert_eq!(result["kind"], $kind, "{}: {}", $id, result);
            calls += 1;
            result
        }};
    }

    let recipe = "recipe.miner.extract_iron_ore";
    for (wear, material, nominal, expected) in [
        (199_999, "iron_ore", 9, 13),
        (200_000, "iron_ore", 9, 13),
        (200_000, "water_ice_fuel", 3, 0),
        (200_000, "sensor_pack", 64, 96),
        (200_000, "sensor_pack", 65, 97),
    ] {
        step!(SLOTS, "read_presence", {"kind":"base","base":1});
        step!(SLOTS, "decode_registry", {"kind":"presence","base":1,"present":true});
        step!(SLOTS, "read_slot", {"kind":"registry","base":1,"decoded":true});
        let effective = step!(SLOTS, "effective", {
            "kind":"slot","base":1,"factory":2,
            "row":{"rack":true,"active":true,"remaining":1,"factory":2}
        });
        assert_eq!(effective["slots"], 2);
        let capacity = step!(PLAN, "read_jobs", {
            "kind":"durability","durability_ppm":wear,"effective":effective
        });
        let slots = capacity["slots"].as_u64().unwrap();
        if wear == 199_999 {
            assert_eq!(slots, 1);
            step!(PLAN, "busy", {"kind":"jobs","slots":slots,"jobs":1});
            continue;
        }
        assert_eq!(slots, 2);
        step!(PLAN, "read_planner", {"kind":"jobs","slots":slots,"jobs":1});
        let consume = step!(PLAN, "next_stack", {"kind":"planner","reason":null});
        assert_eq!(consume["label"], "consume");
        let produce = step!(PLAN, "next_stack", {
            "kind":"stack","label":consume["label"],"row":null
        });
        assert_eq!(produce["label"], "produce");
        let row = step!(PLAN, "next_stack", {
            "kind":"stack","label":produce["label"],
            "row":{"text":material,"amount":nominal,"more":false}
        });
        let mut byproduct = step!(PLAN, "next_stack", {
            "kind":"stack","label":row["label"],"row":null
        });
        assert_eq!(byproduct["label"], "byproduct");
        if expected == 0 {
            byproduct = step!(PLAN, "next_stack", {
                "kind":"stack","label":byproduct["label"],
                "row":{"text":"iron_ingot","amount":500,"more":false}
            });
        }
        step!(PLAN, "read_counts", {"kind":"stack","label":byproduct["label"],"row":null});
        let first = step!(PLAN, "next_output", {
            "kind":"counts","accepted_batches":1,"products":1
        });
        let scale = step!(PLAN, "scale", {
            "kind":"output","cursor":first["cursor"],"amount":nominal
        });
        let ore = material != "sensor_pack";
        let kind = if ore { "read_site" } else { "next" };
        let product = step!(REVEAL, kind, {
            "kind":"product","material":material,"amount":scale["amount"]
        });
        let rule = step!(REVEAL, "read_site", {"kind":"recipe","id":recipe});
        let lookup = step!(YIELD, "lookup", {
            "kind":"choose","nominal":scale["amount"],"product":product,"recipe":rule
        });
        let basis = if ore { "product" } else { "recipe" };
        assert_eq!(lookup["basis"], basis);
        let key = match lookup["basis"].as_str().unwrap() {
            "product" => material,
            "recipe" => recipe,
            _ => panic!("invalid lookup basis"),
        };
        let amount = step!(YIELD, "amount", {
            "kind":"scale","key":key,"fragment":"metal","nominal":scale["amount"]
        });
        assert_eq!(amount["amount"], expected);
        assert_eq!(amount["keep"], expected > 0);
        let kind = if expected == 0 {
            "next_output"
        } else {
            "read_validator"
        };
        let scaled = step!(PLAN, kind, {
            "kind":"scaled","positive":scale["positive"],"amount":amount["amount"]
        });
        let next = if scaled["kind"] == "next_output" {
            scaled
        } else if material == "sensor_pack" {
            // Check the original product tuple, even when yield used the recipe.
            let paid = step!(PLAN, "charge_validator", {
                "kind":"validator","check":scaled["check"],"present":true
            });
            let kind = if expected == 97 {
                "output_limit"
            } else {
                "next_output"
            };
            let result = step!(PLAN, kind, {"kind":"limit","check":paid["check"],"limit":96});
            if result["kind"] == "output_limit" {
                assert_eq!(result["check"]["amount"], 97);
                assert_eq!(result["limit"], 96);
                continue;
            }
            result
        } else {
            step!(PLAN, "next_output", {
                "kind":"validator","check":scaled["check"],"present":false
            })
        };
        let mut tail = step!(PLAN, "next_output", {
            "kind":"output","cursor":next["cursor"],"amount":null
        });
        if expected == 0 {
            // The byproduct is validated without scaling. It cannot turn a
            // rounded-away production list into a valid one.
            let ask = step!(PLAN, "read_validator", {
                "kind":"output","cursor":tail["cursor"],"amount":500
            });
            let paid = step!(PLAN, "charge_validator", {
                "kind":"validator","check":ask["check"],"present":true
            });
            tail = step!(PLAN, "next_output", {
                "kind":"limit","check":paid["check"],"limit":500
            });
        }
        let kind = if expected == 0 {
            "empty_production"
        } else {
            "read_stage"
        };
        step!(PLAN, kind, {"kind":"output","cursor":tail["cursor"],"amount":null});
    }
    assert_eq!(calls, 93);
}
