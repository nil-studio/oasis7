//! Private read-side projection only. Bind every step to the same paid
//! snapshot, factory, original row, cursor and previous output. Use injective
//! handles for whole strings and typed ledgers. The host keeps ordered maps,
//! raw keys, validation, read charges and report assembly. Never apply quotes.
//! Abort on failed reads or calls. Only a native registry decode failure
//! selects the default registry. Null rows denote certified exhaustion.
//!
//! Start at Factory. Visit every mount in map order including inactive rows.
//! Read the spec, then visit held records in map order starting with any=false.
//! Keep original records, not just their stacks. Carry ScanPending.tally to
//! the first measured kind. Visit all pending jobs via industrial.output_container
//! Source. On ScanStacks process products then byproducts. Next process stacks
//! of the selected held records. For both scans use its Stack with planned=false
//! and the actual amount. On ReadAggregate use Aggregate here, independently
//! per raw material and per map. Native += wraps unless overflow checks are
//! enabled, in which case abort on overflow. Never use write-side Add.
//!
//! Track all spec keys, then inspect the output ledger. Ledger.empty includes
//! an absent map. For each positive balance use industrial.output_container
//! Settled and Tag with exact spec membership, adding only Track keys. Union
//! all in-flight keys then all held keys. Iterate the unique raw keys in
//! string order. For each, re-read ledger_balance with the same World fallback,
//! then both aggregates and the optional capacity in that order.
//!
//! Feed Compare.settled and the raw kind to industrial.byproduct_clearance
//! Compare, including zero stock. Bind its final Comparison to Compared.
//! Quote clear first and any route second, even if the first quote blocks.
//! Retain both results under the original key before adding a present entry.
//! Carry tally forward. Finish takes the spec's slot limit or null. Only then
//! copy base slots and run industrial.recipe_slots with a fresh factory and
//! registry lookup as requested. Displayed mounts do not grant recipe slots.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Target {
    Factory { id: u64 },
    Site { id: u64 },
    Other {},
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Stack {
    ReadAggregate { units: u64 },
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Tally {
    used: u8,
    pressure: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Amounts {
    settled_amount: u64,
    in_flight_reserved_amount: u64,
    buffer_held_amount: u64,
    committed_total: u64,
    capacity_limit: u64,
    remaining_capacity: u64,
    saturated: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Projection {
    tally: Tally,
    #[serde(deserialize_with = "Option::deserialize")]
    amounts: Option<Amounts>,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Route {
    Quote { base: i64, requested: i64 },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Classification {
    Comparison {
        is_byproduct: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        clear: Option<i64>,
        #[serde(deserialize_with = "Option::deserialize")]
        route: Option<Route>,
    },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Factory {
        found: bool,
    },
    Registry {
        decoded: bool,
    },
    Mount {
        factory: u64,
        site: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Target>,
    },
    Held {
        factory: u64,
        any: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<u64>,
    },
    Aggregate {
        #[serde(deserialize_with = "Option::deserialize")]
        prior: Option<u64>,
        result: Stack,
    },
    Ledger {
        world: bool,
        empty: bool,
    },
    Measure {
        tally: Tally,
        spec: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        settled: Option<i64>,
        #[serde(deserialize_with = "Option::deserialize")]
        in_flight: Option<u64>,
        #[serde(deserialize_with = "Option::deserialize")]
        held: Option<u64>,
        #[serde(deserialize_with = "Option::deserialize")]
        limit: Option<u64>,
    },
    Compared {
        projection: Projection,
        result: Classification,
    },
    Finish {
        factory: u64,
        tally: Tally,
        #[serde(deserialize_with = "Option::deserialize")]
        slots: Option<u8>,
    },
}

#[derive(Serialize)]
pub struct Entry {
    is_byproduct: bool,
    #[serde(flatten)]
    amounts: Amounts,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    NoView,
    ReadRegistry,
    ScanMounts {
        use_default: bool,
    },
    NextMount {
        keep: bool,
    },
    ReadSpec,
    NextHeld {
        keep: bool,
        any: bool,
    },
    ScanPending {
        tally: Tally,
    },
    Store {
        total: u64,
        overflow: bool,
    },
    ScanBalances {
        use_materials: bool,
    },
    Compare {
        settled: i64,
        projection: Projection,
    },
    Project {
        tally: Tally,
        entry: Option<Entry>,
        clear: Option<i64>,
        route: Option<Route>,
    },
    ReadRecipeSlots {
        factory: u64,
        distinct_slots_used: u8,
        is_backpressured: bool,
    },
    InvalidStep,
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Factory { found: false } => NoView,
        I::Factory { found: true } => ReadRegistry,
        I::Registry { decoded } => ScanMounts {
            use_default: !decoded,
        },
        I::Mount {
            factory,
            site,
            row: target,
        } => {
            let keep = match target {
                None => return ReadSpec,
                Some(Target::Factory { id }) => id == factory,
                Some(Target::Site { id }) => id == site,
                Some(Target::Other {}) => false,
            };
            NextMount { keep }
        }
        I::Held { factory, any, row } => match row {
            Some(id) => {
                let keep = id == factory;
                NextHeld {
                    keep,
                    any: any || keep,
                }
            }
            None => ScanPending {
                tally: Tally {
                    used: 0,
                    pressure: any,
                },
            },
        },
        I::Aggregate {
            prior,
            result: Stack::ReadAggregate { units },
        } => {
            if units == 0 || units > i64::MAX as u64 {
                return InvalidStep;
            }
            let (total, overflow) = prior.unwrap_or(0).overflowing_add(units);
            Store { total, overflow }
        }
        I::Ledger { world, empty } => ScanBalances {
            use_materials: world && empty,
        },
        I::Measure {
            mut tally,
            spec,
            settled,
            in_flight,
            held,
            limit,
        } => {
            if !spec && limit.is_some() {
                return InvalidStep;
            }
            let settled = settled.unwrap_or(0).max(0);
            let settled_amount = settled as u64;
            let in_flight_reserved_amount = in_flight.unwrap_or(0);
            let buffer_held_amount = held.unwrap_or(0);
            let committed_total = settled_amount
                .saturating_add(in_flight_reserved_amount)
                .saturating_add(buffer_held_amount);
            let capacity_limit = limit.unwrap_or(u64::MAX);
            if committed_total > 0 {
                tally.used = tally.used.saturating_add(1);
            }
            let saturated = spec && committed_total >= capacity_limit;
            tally.pressure |= saturated;
            let amounts = (spec || committed_total > 0).then_some(Amounts {
                settled_amount,
                in_flight_reserved_amount,
                buffer_held_amount,
                committed_total,
                capacity_limit,
                remaining_capacity: capacity_limit.saturating_sub(committed_total),
                saturated,
            });
            Compare {
                settled,
                projection: Projection { tally, amounts },
            }
        }
        I::Compared {
            projection,
            result: classification,
        } => {
            let Classification::Comparison {
                is_byproduct,
                clear,
                route,
            } = classification;
            if let Some(amount) = clear {
                let stock = projection.amounts.as_ref().map(|row| row.settled_amount);
                if !is_byproduct || amount <= 0 || stock != Some(amount as u64) {
                    return InvalidStep;
                }
            } else if route.is_some() {
                return InvalidStep;
            }
            Project {
                tally: projection.tally,
                entry: projection.amounts.map(|amounts| Entry {
                    is_byproduct,
                    amounts,
                }),
                clear,
                route,
            }
        }
        I::Finish {
            factory,
            tally,
            slots,
        } => ReadRecipeSlots {
            factory,
            distinct_slots_used: tally.used,
            is_backpressured: tally.pressure || slots.is_some_and(|max| tally.used >= max),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Input, decide};
    use serde_json::{Value, json};

    fn run(action: Value) -> Value {
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let input: Input = serde_cbor::from_slice(&bytes).unwrap();
        serde_json::to_value(decide(input)).unwrap()
    }

    fn measure() -> Value {
        json!({
            "kind":"measure","tally":{"used":0,"pressure":false},"spec":true,
            "settled":10,"in_flight":2,"held":null,"limit":12
        })
    }

    #[test]
    fn missing_factory_stops_before_registry_fallback() {
        let factory = json!({"kind":"factory","found":false});
        assert_eq!(run(factory)["kind"], "no_view");
        let registry = json!({"kind":"registry","decoded":false});
        let expected = json!({"kind":"scan_mounts","use_default":true});
        assert_eq!(run(registry), expected);
    }

    #[test]
    fn mounts_include_site_matches_without_an_active_filter() {
        let mount = |row| {
            run(json!({
                "kind":"mount","factory":2,"site":3,"row":row
            }))
        };
        for (kind, id, keep) in [
            ("factory", 2, true),
            ("factory", 3, false),
            ("site", 2, false),
            ("site", 3, true),
        ] {
            let result = mount(json!({"kind":kind,"id":id}));
            assert_eq!(result["keep"], keep);
        }
        assert_eq!(mount(Value::Null)["kind"], "read_spec");
    }

    #[test]
    fn matching_held_record_blocks_even_with_no_positive_stack() {
        let visit = |row, any| {
            run(json!({
                "kind":"held","factory":2,"row":row,"any":any
            }))
        };
        let first = visit(json!(2), json!(false));
        let other = visit(json!(3), first["any"].clone());
        assert_eq!(other["keep"], false);
        let end = visit(Value::Null, other["any"].clone());
        assert_eq!(end["tally"], json!({"used":0,"pressure":true}));
    }

    #[test]
    fn positive_stack_aggregation_reports_native_wrap() {
        let add = |prior, units| {
            run(json!({
                "kind":"aggregate","prior":prior,
                "result":{"kind":"read_aggregate","units":units}
            }))
        };
        let first = add(Value::Null, 2);
        assert_eq!(first["total"], 2);
        let next = add(json!(u64::MAX), 2);
        assert_eq!(next["total"], 1);
        assert_eq!(next["overflow"], true);
        assert_eq!(add(Value::Null, 0)["kind"], "invalid_step");
    }

    #[test]
    fn only_empty_world_maps_use_materials() {
        for (world, empty, expected) in [
            (true, true, true),
            (true, false, false),
            (false, true, false),
        ] {
            let action = json!({"kind":"ledger","world":world,"empty":empty});
            assert_eq!(run(action)["use_materials"], expected);
        }
    }

    #[test]
    fn capacity_equality_blocks_and_preserves_both_quote_requests() {
        let result = run(measure());
        let route = json!({"kind":"quote","base":8,"requested":2});
        let action = json!({
            "kind":"compared","projection":result["projection"],
            "result":{"kind":"comparison","is_byproduct":true,"clear":10,"route":route}
        });
        let expected = json!({
            "kind":"project","tally":{"used":1,"pressure":true},"clear":10,"route":route,
            "entry":{"is_byproduct":true,"settled_amount":10,"in_flight_reserved_amount":2,
                     "buffer_held_amount":0,"committed_total":12,"capacity_limit":12,
                     "remaining_capacity":0,"saturated":true}
        });
        assert_eq!(run(action), expected);
    }

    #[test]
    fn held_and_pending_are_distinct_and_only_settled_is_quotable() {
        let mut action = measure();
        action["held"] = json!(3);
        action["tally"]["pressure"] = json!(true);
        let out = run(action);
        assert_eq!(out["settled"], 10);
        let row = &out["projection"]["amounts"];
        assert_eq!(row["settled_amount"], 10);
        assert_eq!(row["in_flight_reserved_amount"], 2);
        assert_eq!(row["buffer_held_amount"], 3);
        assert_eq!(row["committed_total"], 15);
        assert_eq!(row["remaining_capacity"], 0);
    }

    #[test]
    fn zero_limit_saturates_a_visible_empty_kind_without_using_a_slot() {
        let mut action = measure();
        action["settled"] = json!(-1);
        action["in_flight"] = Value::Null;
        action["limit"] = json!(0);
        let out = run(action);
        assert_eq!(out["settled"], 0);
        let view = &out["projection"];
        assert_eq!(view["amounts"]["committed_total"], 0);
        assert_eq!(view["tally"], json!({"used":0,"pressure":true}));
    }

    #[test]
    fn no_spec_omits_empty_but_does_not_hide_real_output() {
        let mut action = measure();
        action["spec"] = json!(false);
        action["limit"] = Value::Null;
        action["settled"] = Value::Null;
        let out = run(action.clone());
        let amounts = &out["projection"]["amounts"];
        assert_eq!(amounts["committed_total"], 2);
        assert_eq!(amounts["remaining_capacity"], u64::MAX - 2);
        action["in_flight"] = Value::Null;
        assert!(run(action)["projection"]["amounts"].is_null());
    }

    #[test]
    fn uncapped_maximum_saturates_only_with_spec_and_counts_clamp() {
        for spec in [false, true] {
            let mut action = measure();
            action["spec"] = json!(spec);
            action["limit"] = Value::Null;
            action["tally"]["used"] = json!(255);
            action["in_flight"] = json!(u64::MAX);
            let result = run(action);
            let view = &result["projection"];
            assert_eq!(view["tally"]["used"], 255);
            assert_eq!(view["amounts"]["committed_total"], u64::MAX);
            assert_eq!(view["amounts"]["saturated"], spec);
        }
    }

    #[test]
    fn slot_equality_is_pressure_before_the_fresh_recipe_slot_read() {
        let finish = |slots| {
            run(json!({
                "kind":"finish","factory":2,"tally":{"used":2,"pressure":false},"slots":slots
            }))
        };
        let expected = json!({
            "kind":"read_recipe_slots","factory":2,"distinct_slots_used":2,
            "is_backpressured":true
        });
        assert_eq!(finish(json!(2)), expected);
        assert_eq!(finish(json!(3))["is_backpressured"], false);
        assert_eq!(finish(Value::Null)["is_backpressured"], false);
    }

    #[test]
    fn reject_a_different_stock_or_incomplete_comparison() {
        let mut action = json!({
            "kind":"compared","projection":run(measure())["projection"],
            "result":{"kind":"comparison","is_byproduct":true,"clear":12,"route":null}
        });
        assert_eq!(run(action.clone())["kind"], "invalid_step");
        let _ = action["result"].as_object_mut().unwrap().remove("route");
        assert!(serde_json::from_value::<Input>(action).is_err());
    }
}
