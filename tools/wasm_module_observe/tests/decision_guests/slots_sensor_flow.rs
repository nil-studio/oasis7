//! Private capability reads at two consumers. No write authorization.
//! The reserved-order guard and confirmation each read effective slots
//! from their own fixture. Never reuse a previous frame's decision.
use super::{ORDER, REVEAL, SENSOR, SLOTS};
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

    for active in [false, true] {
        let schedule = "schedule_recipe_with_module";
        let scan = step!(SLOTS, "read_order", {"kind":"gate","action":schedule});
        let held = step!(SLOTS, "read_order", {
            "kind":"order","factory":2,"reserved":scan["reserved"],
            "row":{"factory":2,"phase":"production_blocked"}
        });
        let jobs = step!(SLOTS, "read_job", {
            "kind":"order","factory":2,"reserved":held["reserved"],"row":null
        });
        assert_eq!(jobs["reserved"], 1);
        step!(SLOTS, "read_factory", {
            "kind":"job","factory":2,"action":schedule,"reserved":jobs["reserved"],
            "jobs":jobs["jobs"],"row_factory":null
        });
        let base = step!(SLOTS, "read_base", {"kind":"guard_factory","base":1});
        macro_rules! effective {
            ($count:expr) => {{
                let count = $count;
                step!(SLOTS, "read_presence", {"kind":"base","base":count});
                step!(SLOTS, "decode_registry", {"kind":"presence","base":count,"present":true});
                step!(SLOTS, "read_slot", {"kind":"registry","base":count,"decoded":true});
                let kind = if active { "effective" } else { "read_slot" };
                let seen = step!(SLOTS, kind, {
                    "kind":"slot","base":count,"factory":2,
                    "row":{"rack":true,"active":active,"remaining":1,"factory":2}
                });
                if active {
                    seen
                } else {
                    step!(SLOTS, "effective", {"kind":"slot","base":count,"factory":2,"row":null})
                }
            }};
        }
        let capacity = effective!(&base["base"]);
        let kind = if active { "pass" } else { "denied" };
        let guard = step!(SLOTS, kind, {
            "kind":"check","jobs":jobs["jobs"],"reserved":jobs["reserved"],"result":capacity
        });
        let need = step!(ORDER, "read_effective_slots", {"kind":"jobs_end","count":0,"active":1});
        let second = effective!(&json!(1));
        assert_eq!(capacity, second);
        let next = if active {
            "check_input_ledger"
        } else {
            "denied"
        };
        let result = step!(ORDER, next, {
            "kind":"slots","jobs":need["jobs"],"effective":second["slots"]
        });
        if !active {
            assert_eq!(guard["reason"], "factory_capacity_reserved_by_agent_order");
            assert_eq!(result["reason"], "factory_capacity_reserved");
        }
    }

    // The survey checks eligibility, including an active site authority
    // matching the requested location. A failed native decode has no bonus.
    for decoded in [true, false] {
        step!(REVEAL, "read_freshness", {
            "kind":"slot","revealed":false,"trigger":"sensor_pack_survey"
        });
        let start = step!(SENSOR, "read_registry", {"kind":"current","now":9});
        let kind = if decoded { "next" } else { "read_time" };
        let scan = step!(SENSOR, kind, {"kind":"registry","decoded":decoded});
        let end = if decoded {
            let site = step!(SENSOR, "read_site", {
                "kind":"slot","observer":1,"scope":2,"count":scan["count"],
                "row":{"item":"sensor_pack","status":"active","remaining_service_units":1,
                       "target":{"class":"site","id":3}}
            });
            assert_eq!(site["id"], 3);
            let matched = step!(SENSOR, "next", {
                "kind":"site","scope":site["scope"],"count":site["count"],
                "row":{"active":true,"location":2}
            });
            step!(SENSOR, "read_time", {
                "kind":"slot","observer":1,"scope":2,"count":matched["count"],"row":null
            })
        } else {
            scan
        };
        let view = step!(SENSOR, "freshness", {
            "kind":"finish","count":end["count"],"assessed_tick":start["assessed_tick"],
            "base_ttl_ticks":start["base_ttl_ticks"],"now":9
        });
        assert_eq!(view["is_fresh_at_current_tick"], true);
        let decision = if decoded {
            "read_factory"
        } else {
            "sensor_required"
        };
        step!(REVEAL, decision, {"kind":"survey","eligible":view["hazard_forecast_eligible"]});
    }
    assert_eq!(calls, 47);
}
