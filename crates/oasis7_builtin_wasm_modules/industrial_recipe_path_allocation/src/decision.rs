//! Private plan_recipe_path_amounts steps on one funded snapshot. Keep the
//! host's charge_work, reserve_bytes, reserve and sort charges at their exact
//! points. Abort on source, capacity or budget failure. Hold the reservation
//! through consumption. No step authorizes reading or consuming a path.
//!
//! Use injective handles for exact outer keys and typed ledgers, not embedded
//! path IDs. Never sort by handle. After the initial visit Start can end the
//! plan without reserving. Otherwise reserve before visiting consume stacks.
//! Normalize each paid kind in UTF-8 chunks (at most 1024 bytes per call).
//! Concatenate folded text and slice from the first nonblank chunk's start
//! to the last nonblank chunk's end, offset by preceding byte lengths. No
//! such chunk means the empty key. Use these byte ranges, not Unicode case
//! folding. Intern the result as material; keep the first spelling for the
//! native table and the current raw key for a requirement overflow.
//!
//! Stack receives the trimmed byte length. On ReadRequirement charge the
//! lookup and Merge in input order (prior zero if absent). Then collect and
//! sort exact path IDs and only then collect, sort and deduplicate submitted
//! route IDs. Visit each sorted path, including duplicates. ReadPath asks for
//! the completed row; charge the destination comparison only if it exists.
//! ReadMaterial pays for the kind and the lookup, even for an empty key.
//! Only ReadRemaining permits the latest residual read at this outer key.
//!
//! Store Accepted privately. Track unseen from the distinct submitted count
//! and extra from false. When scan_routes, visit every route on that path
//! with a paid binary search. A null seen means absent. Mark the hit only
//! on mark=true. Carry extra and unseen across all paths. Only after the
//! final charged route-set visit use Routes. SortGroups requests the paid
//! (normalized kind, exact path ID) sort and grouping charge. Visit only
//! represented groups; sum every path from zero before testing that group.
//! Allocate in that same order, one paid row while remaining is positive.
//! Finish each group before the next. Charge the full retain scan and final
//! sort, publishing only allocated rows by original path ID. The host binds
//! original diagnostics, proofs and atomic consumption to the validated plan.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    path: Key,
    material: Key,
    requested: i64,
    settled: i64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Start {
        paths: u64,
    },
    Normalize {
        text: String,
    },
    Stack {
        bytes: u64,
    },
    Merge {
        raw: Key,
        prior: i64,
        amount: i64,
    },
    Path {
        path: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        previous: Option<Key>,
    },
    Target {
        path: Key,
        ledger: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        to: Option<Key>,
    },
    Material {
        path: Key,
        material: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        requested: Option<i64>,
        settled: i64,
    },
    Remaining {
        binding: Binding,
        available: i64,
        submitted: u64,
    },
    Route {
        extra: bool,
        unseen: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        seen: Option<bool>,
    },
    Routes {
        extra: bool,
        unseen: u64,
    },
    Sum {
        material: Key,
        total: i64,
        available: i64,
    },
    Group {
        material: Key,
        requested: i64,
        total: i64,
    },
    Allocate {
        path: Key,
        available: i64,
        remaining: i64,
    },
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidStep,
    Empty,
    Reserve,
    Folded {
        text: String,
        start: u64,
        end: u64,
    },
    Skip,
    ReadRequirement,
    Required {
        requested: i64,
    },
    Requirement {
        raw: Key,
        amount: i64,
    },
    Duplicate {
        path: Key,
    },
    ReadPath {
        path: Key,
    },
    Missing {
        path: Key,
    },
    Destination {
        path: Key,
    },
    ReadMaterial {
        path: Key,
    },
    MaterialMismatch {
        path: Key,
    },
    Quantity {
        path: Key,
    },
    ReadRemaining {
        binding: Binding,
    },
    Exhausted {
        path: Key,
    },
    Accepted {
        path: Key,
        material: Key,
        requested: i64,
        available: i64,
        scan_routes: bool,
    },
    Marked {
        extra: bool,
        unseen: u64,
        mark: bool,
    },
    RouteSet,
    SortGroups,
    Summed {
        total: i64,
    },
    Overflow {
        material: Key,
    },
    Short {
        material: Key,
        requested: i64,
        available: i64,
    },
    GroupDone,
    Distribute {
        remaining: i64,
    },
    Allocated {
        path: Key,
        amount: i64,
        residual: i64,
        remaining: i64,
    },
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Start { paths: 0 } => Empty,
        I::Start { .. } => Reserve,
        I::Normalize { text } if text.len() > 1024 => InvalidStep,
        I::Normalize { mut text } => {
            text.make_ascii_lowercase();
            Folded {
                start: (text.len() - text.trim_start().len()) as u64,
                end: text.trim_end().len() as u64,
                text,
            }
        }
        I::Stack { bytes: 0 } => Skip,
        I::Stack { .. } => ReadRequirement,
        I::Merge { raw, prior, amount } => match prior.checked_add(amount) {
            Some(requested) => Required { requested },
            None => Requirement { raw, amount },
        },
        I::Path { path, previous } if previous == Some(path) => Duplicate { path },
        I::Path { path, .. } => ReadPath { path },
        I::Target { path, ledger, to } => match to {
            None => Missing { path },
            Some(id) if id != ledger => Destination { path },
            Some(_) => ReadMaterial { path },
        },
        I::Material {
            path,
            material,
            requested,
            settled,
        } => match requested {
            None => MaterialMismatch { path },
            Some(_) if settled < 0 => Quantity { path },
            Some(requested) => ReadRemaining {
                binding: Binding {
                    path,
                    material,
                    requested,
                    settled,
                },
            },
        },
        I::Remaining {
            binding,
            available,
            submitted,
        } => {
            let path = binding.path;
            if available < 0 || available > binding.settled {
                return Quantity { path };
            }
            if available == 0 {
                return Exhausted { path };
            }
            Accepted {
                path,
                material: binding.material,
                requested: binding.requested,
                available,
                scan_routes: submitted != 0,
            }
        }
        I::Route {
            extra,
            unseen,
            seen,
        } => {
            let mark = seen == Some(false);
            let Some(unseen) = unseen.checked_sub(u64::from(mark)) else {
                return InvalidStep;
            };
            Marked {
                extra: extra || seen.is_none(),
                unseen,
                mark,
            }
        }
        I::Routes {
            extra: false,
            unseen: 0,
        } => SortGroups,
        I::Routes { .. } => RouteSet,
        I::Sum {
            material,
            total,
            available,
        } => match total.checked_add(available) {
            Some(total) => Summed { total },
            None => Overflow { material },
        },
        I::Group {
            material,
            requested,
            total,
        } => {
            if total < requested {
                return Short {
                    material,
                    requested,
                    available: total,
                };
            }
            if requested <= 0 {
                return GroupDone;
            }
            Distribute {
                remaining: requested,
            }
        }
        I::Allocate {
            path,
            available,
            remaining,
        } => {
            if available <= 0 || remaining <= 0 {
                return InvalidStep;
            }
            let amount = available.min(remaining);
            Allocated {
                path,
                amount,
                residual: available - amount,
                remaining: remaining - amount,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Input, decide};
    use serde_json::{Value, json};

    fn run(action: Value) -> Value {
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let request: Input = serde_cbor::from_slice(&bytes).unwrap();
        serde_json::to_value(decide(request)).unwrap()
    }

    #[test]
    fn no_paths_skips_reservation_and_every_requirement() {
        for (paths, expected) in [(0, "empty"), (1, "reserve")] {
            let plan = run(json!({"kind":"start","paths":paths}));
            assert_eq!(plan["kind"], expected);
        }
        assert_eq!(run(json!({"kind":"stack","bytes":0}))["kind"], "skip");
        let stack = run(json!({"kind":"stack","bytes":3}));
        assert_eq!(stack["kind"], "read_requirement");
    }

    #[test]
    fn chunk_offsets_preserve_internal_space_and_non_ascii_case() {
        let parts = ["  ", "\u{3000}ÄB ", " ", "C  ", "\t"];
        let mut key = String::new();
        let mut start = None;
        let mut end = 0;
        for part in parts {
            let result = run(json!({"kind":"normalize","text":part}));
            let left = result["start"].as_u64().unwrap() as usize;
            let right = result["end"].as_u64().unwrap() as usize;
            if left < right {
                start.get_or_insert(key.len() + left);
                end = key.len() + right;
            }
            key.push_str(result["text"].as_str().unwrap());
        }
        assert_eq!(&key[start.unwrap()..end], "Äb  c");
    }

    #[test]
    fn signed_requirements_fail_at_the_current_raw_spelling() {
        let merge = |prior: i64, amount: i64| {
            run(json!({
                "kind":"merge","raw":7,"prior":prior,"amount":amount
            }))
        };
        assert_eq!(merge(3, -5), json!({"kind":"required","requested":-2}));
        for (prior, amount) in [(i64::MAX, 1), (i64::MIN, -1)] {
            let error = json!({"kind":"requirement","raw":7,"amount":amount});
            assert_eq!(merge(prior, amount), error);
        }
    }

    #[test]
    fn duplicate_precedes_path_read_then_destination_before_material() {
        let first = run(json!({"kind":"path","path":5,"previous":null}));
        assert_eq!(first, json!({"kind":"read_path","path":5}));
        let repeat = run(json!({"kind":"path","path":5,"previous":first["path"]}));
        assert_eq!(repeat, json!({"kind":"duplicate","path":5}));
        let target = |to: Option<u64>| {
            run(json!({
                "kind":"target","path":5,"ledger":3,"to":to
            }))
        };
        assert_eq!(target(None)["kind"], "missing");
        assert_eq!(target(Some(4))["kind"], "destination");
        assert_eq!(target(Some(3))["kind"], "read_material");
    }

    fn material(requested: Option<i64>, settled: i64) -> Value {
        run(json!({
            "kind":"material","path":7,"material":9,"requested":requested,"settled":settled
        }))
    }

    #[test]
    fn kind_lookup_precedes_settled_check_and_latest_residual_read() {
        assert_eq!(material(None, -1)["kind"], "material_mismatch");
        assert_eq!(material(Some(0), -1)["kind"], "quantity");
        let read = material(Some(0), 0);
        assert_eq!(read["kind"], "read_remaining");
        let latest = |available| {
            run(json!({
                "kind":"remaining","binding":read["binding"],"available":available,"submitted":1
            }))
        };
        assert_eq!(latest(-1)["kind"], "quantity");
        assert_eq!(latest(1)["kind"], "quantity");
        assert_eq!(latest(0)["kind"], "exhausted");
    }

    #[test]
    fn empty_submitted_set_disables_route_scans() {
        let read = material(Some(-2), 10);
        for submitted in [0, 1] {
            let row = run(json!({
                "kind":"remaining","binding":read["binding"],"available":3,"submitted":submitted
            }));
            assert_eq!(row["kind"], "accepted");
            assert_eq!(row["scan_routes"], submitted != 0);
            assert_eq!(row["requested"], -2);
            assert_eq!(row["available"], 3);
        }
    }

    #[test]
    fn repeated_route_counts_once_and_extra_is_deferred_until_all_paths() {
        let visit = |extra: bool, unseen: u64, seen: Option<bool>| {
            run(json!({
                "kind":"route","extra":extra,"unseen":unseen,"seen":seen
            }))
        };
        let hit = visit(false, 1, Some(false));
        assert_eq!(hit["mark"], true);
        assert_eq!(hit["unseen"], 0);
        let repeat = visit(false, 0, Some(true));
        assert_eq!(repeat["mark"], false);
        assert_eq!(repeat["unseen"], 0);
        let extra = visit(false, 1, None);
        assert_eq!(extra["kind"], "marked");
        assert_eq!(extra["unseen"], 1);
        let last = visit(extra["extra"].as_bool().unwrap(), 1, Some(false));
        assert_eq!(last["extra"], true);
        for (extra, unseen) in [(true, 0), (false, 1), (false, 0)] {
            let result = run(json!({"kind":"routes","extra":extra,"unseen":unseen}));
            let ok = !extra && unseen == 0;
            let expected = if ok { "sort_groups" } else { "route_set" };
            assert_eq!(result["kind"], expected);
        }
    }

    #[test]
    fn group_sum_checks_all_paths_even_when_the_first_covers_demand() {
        let first = run(json!({"kind":"sum","material":9,"total":0,"available":1}));
        let second = run(json!({
            "kind":"sum","material":9,"total":first["total"],"available":i64::MAX
        }));
        assert_eq!(second, json!({"kind":"overflow","material":9}));
    }

    #[test]
    fn short_and_nonpositive_groups_never_enter_distribution() {
        let group = |requested: i64| {
            run(json!({
                "kind":"group","material":9,"requested":requested,"total":5
            }))
        };
        let short = json!({"kind":"short","material":9,"requested":6,"available":5});
        assert_eq!(group(6), short);
        assert_eq!(group(0)["kind"], "group_done");
        assert_eq!(group(-1)["kind"], "group_done");
        assert_eq!(group(5)["remaining"], 5);
    }

    #[test]
    fn sorted_distribution_stops_after_partial_second_path() {
        let group = run(json!({
            "kind":"group","material":9,"requested":5,"total":8
        }));
        let mut remaining = group["remaining"].clone();
        let mut rows = Vec::new();
        for (path, available) in [(6, 2), (7, 5), (8, 1)] {
            if remaining == 0 {
                break;
            }
            let row = run(json!({
                "kind":"allocate","path":path,"available":available,"remaining":remaining
            }));
            remaining = row["remaining"].clone();
            rows.push(row);
        }
        let expected = json!([
            {"kind":"allocated","path":6,"amount":2,"residual":0,"remaining":3},
            {"kind":"allocated","path":7,"amount":3,"residual":2,"remaining":0}
        ]);
        assert_eq!(Value::Array(rows), expected);
    }

    #[test]
    fn missing_is_distinct_from_null_and_host_authority_is_not_an_input() {
        for bad in [
            json!({"kind":"route","extra":false,"unseen":0}),
            json!({"kind":"target","path":4,"ledger":5}),
            json!({"kind":"path","path":1}),
            json!({"kind":"material","path":1,"material":9,"settled":0}),
            json!({"kind":"start","paths":0,"approved":true}),
        ] {
            assert!(serde_json::from_value::<Input>(bad).is_err());
        }
    }
}
