//! Private TransferMaterial route resolution. Bind the graph, request,
//! latest RouteSource overlay and all cursors to one candidate. The host
//! retains typed ledger identity, graph traversal, is_available, storage,
//! native charges, cancellation, reservation, path digest and publication.
//! Keys denote exact typed values or whole untrimmed outer map keys.
//!
//! After paying for the original kind, feed contiguous UTF-8 chunks to
//! Start up to the first nonblank chunk or exhaustion. Keep the whole
//! request. ReadLegacy pays for the lookup even with a list. On a hit
//! charge the edge and destination before Legacy. ReadRequested restarts
//! lookup even for that same legacy ID. Pay each lookup and hit separately.
//! CheckKind compares aligned slices of the globally trimmed input and raw
//! stored kind, with an empty suffix for any excess on one side. Never
//! normalize the stored bytes. For legacy tuples carry the returned probe
//! through all chunks before checking distance and optional priority.
//! Only pay visited comparisons when requested,
//! starting with the origin then each previous destination in order.
//!
//! Explicit capacity probes follow structural validation of the whole
//! path. During search, probe each edge before checking visited ledgers.
//! Charge current vs target on every Frame, then scan only on ScanEdges.
//! A frame already opened finishes all siblings. Carry the updated global
//! search count on return. Compare rejected IDs with the original charges.
//!
//! PricePath and Compare use logistics.route_selection on the same nonempty
//! path, with the original amount. On ReadId continue its paid tie-break.
//! Retain the path and Priced payload on Take or Replace. After search,
//! pass the winning payload to Best. Routed uses the first edge's kind
//! and priority. Direct keeps the untrimmed request kind and no route
//! priority. A rejection remains a rejection on both action lanes. Only
//! the quote may retry via logistics.transfer_quote_outcome, reusing
//! structural probes without automatically rerouting.
use serde::{Deserialize, Serialize};

type Key = u64;
const MAX_HOPS: u64 = 8;
const MAX_SEARCHES: u64 = 4096;
const MAX_DISTANCE_KM: i64 = 10_000;

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Path {
    Explicit,
    Search,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Probe {
    Legacy {
        distance_km: i64,
        actual_km: i64,
        #[serde(deserialize_with = "Option::deserialize")]
        priority: Option<Priority>,
        actual_priority: Priority,
    },
    Explicit,
    Search,
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    Urgent,
    Standard,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LegacyRow {
    from: Key,
    to: Key,
    distance_km: i64,
    priority: Priority,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Price {
    Unpriceable {},
    Priced {
        distance_km: i64,
        tariff: i64,
        #[serde(rename = "loss")]
        _loss: i64,
    },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Start {
        chunk: String,
        last: bool,
        legacy: bool,
        listed: u64,
        auto: bool,
        distance_km: i64,
    },
    Legacy {
        listed: u64,
        from: Key,
        to: Key,
        distance_km: i64,
        #[serde(deserialize_with = "Option::deserialize")]
        priority: Option<Priority>,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<LegacyRow>,
    },
    Edge {
        path: Path,
        current: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        from: Option<Key>,
    },
    Kind {
        probe: Probe,
        requested: String,
        stored: String,
        last: bool,
    },
    Visited {
        path: Path,
        ledger: Key,
        next: Key,
        last: bool,
        searches: u64,
    },
    Destination {
        current: Key,
        target: Key,
    },
    Capacity {
        path: Path,
        available: bool,
        auto: bool,
        last: bool,
    },
    Frame {
        current: Key,
        target: Key,
        searches: u64,
        hops: u64,
        rejected_hops: u64,
    },
    RejectedId {
        outer: Key,
        requested: Key,
        last: bool,
    },
    Price {
        path: Path,
        prior: bool,
        result: Price,
    },
    Best {
        reroute_count: u32,
        #[serde(deserialize_with = "Option::deserialize")]
        result: Option<Price>,
    },
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    NextChunk,
    ReadLegacy,
    MissingRoute,
    LegacyTupleMismatch,
    ReadRequested { hops: u64 },
    CheckKind { probe: Probe },
    CheckVisited,
    Extend { searches: u64 },
    CheckCapacity,
    BeginSearch { reroute_count: u32 },
    ScanEdges,
    NextEdge,
    Backtrack,
    CompareRejectedId,
    PricePath,
    Take,
    Compare,
    Denied { note: &'static str },
    ExcessiveDistance { distance_km: i64 },
    Direct {
        distance_km: i64,
        tariff: i64,
        reroute_count: u32,
    },
    Routed {
        distance_km: i64,
        tariff: i64,
        reroute_count: u32,
    },
    InvalidStep,
}

const INVALID_PATH: Decision = Decision::Denied {
    note: "logistics route path is cyclic, disconnected, or incompatible",
};
const NO_PATH: Decision = Decision::Denied {
    note: "no available logistics path to destination",
};

fn requested(hops: u64) -> Decision {
    if (1..=MAX_HOPS).contains(&hops) {
        Decision::ReadRequested { hops }
    } else {
        INVALID_PATH
    }
}

fn incompatible(path: Path) -> Decision {
    match path {
        Path::Explicit => INVALID_PATH,
        Path::Search => Decision::NextEdge,
    }
}

fn compare_kind(probe: Probe, requested: &str, stored: &str, last: bool) -> Decision {
    use self::Decision::*;
    let matches = stored.len() == requested.len()
        && stored
            .bytes()
            .zip(requested.bytes())
            .all(|(a, b)| a == b.to_ascii_lowercase());
    if !matches {
        return match probe {
            Probe::Legacy { .. } => LegacyTupleMismatch,
            Probe::Explicit => INVALID_PATH,
            Probe::Search => NextEdge,
        };
    }
    if !last {
        return CheckKind { probe };
    }
    match probe {
        Probe::Legacy {
            distance_km,
            actual_km,
            priority,
            actual_priority,
        } => {
            if distance_km != actual_km || priority.is_some_and(|p| p != actual_priority) {
                LegacyTupleMismatch
            } else {
                ReadRequested { hops: 1 }
            }
        }
        Probe::Explicit => CheckVisited,
        Probe::Search => CheckCapacity,
    }
}

fn finish(distance_km: i64, tariff: i64, reroute_count: u32) -> Decision {
    if distance_km > MAX_DISTANCE_KM {
        Decision::ExcessiveDistance { distance_km }
    } else {
        Decision::Routed {
            distance_km,
            tariff,
            reroute_count,
        }
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Start {
            chunk,
            last,
            legacy,
            listed,
            auto,
            distance_km,
        } => {
            if chunk.trim().is_empty() {
                if last {
                    Denied {
                        note: "material kind cannot be empty",
                    }
                } else {
                    NextChunk
                }
            } else if legacy {
                ReadLegacy
            } else if listed != 0 {
                requested(listed)
            } else if auto {
                BeginSearch { reroute_count: 0 }
            } else if distance_km > MAX_DISTANCE_KM {
                ExcessiveDistance { distance_km }
            } else {
                Direct {
                    distance_km,
                    tariff: 0,
                    reroute_count: 0,
                }
            }
        }
        I::Legacy {
            listed,
            from,
            to,
            distance_km,
            priority,
            row,
        } => {
            let Some(edge) = row else {
                return MissingRoute;
            };
            if listed != 0 {
                requested(listed)
            } else if edge.from != from || edge.to != to {
                LegacyTupleMismatch
            } else {
                CheckKind {
                    probe: Probe::Legacy {
                        distance_km,
                        actual_km: edge.distance_km,
                        priority,
                        actual_priority: edge.priority,
                    },
                }
            }
        }
        I::Edge {
            path,
            current,
            from,
        } => {
            if from != Some(current) {
                incompatible(path)
            } else {
                let probe = match path {
                    Path::Explicit => Probe::Explicit,
                    Path::Search => Probe::Search,
                };
                CheckKind { probe }
            }
        }
        I::Kind {
            probe,
            requested,
            stored,
            last,
        } => compare_kind(probe, &requested, &stored, last),
        I::Visited {
            path,
            ledger,
            next,
            last,
            searches,
        } => {
            if ledger == next {
                incompatible(path)
            } else if !last {
                CheckVisited
            } else {
                let searches = match path {
                    Path::Explicit => searches,
                    Path::Search => searches.saturating_add(1),
                };
                Extend { searches }
            }
        }
        I::Destination { current, target } => {
            if current == target {
                CheckCapacity
            } else {
                INVALID_PATH
            }
        }
        I::Capacity {
            path,
            available,
            auto,
            last,
        } => match (path, available) {
            (Path::Search, false) => NextEdge,
            (Path::Search, true) => CheckVisited,
            (Path::Explicit, false) if auto => BeginSearch { reroute_count: 1 },
            (Path::Explicit, false) => Denied {
                note: "requested logistics path is unavailable or at capacity",
            },
            (Path::Explicit, true) if last => PricePath,
            (Path::Explicit, true) => CheckCapacity,
        },
        I::Frame {
            current,
            target,
            searches,
            hops,
            rejected_hops,
        } => {
            if current == target {
                if hops == 0 {
                    Backtrack
                } else if rejected_hops == hops {
                    CompareRejectedId
                } else {
                    PricePath
                }
            } else if searches >= MAX_SEARCHES || hops >= MAX_HOPS {
                Backtrack
            } else {
                ScanEdges
            }
        }
        I::RejectedId {
            outer,
            requested,
            last,
        } => {
            if outer != requested {
                PricePath
            } else if last {
                Backtrack
            } else {
                CompareRejectedId
            }
        }
        I::Price {
            path: Path::Explicit,
            result,
            ..
        } => match result {
            Price::Unpriceable {} => NO_PATH,
            Price::Priced {
                distance_km,
                tariff,
                ..
            } => finish(distance_km, tariff, 0),
        },
        I::Price {
            path: Path::Search,
            prior,
            result,
        } => match result {
            Price::Unpriceable {} => Backtrack,
            Price::Priced { .. } if prior => Compare,
            Price::Priced { .. } => Take,
        },
        I::Best { result: None, .. } => NO_PATH,
        I::Best {
            result: Some(price),
            reroute_count,
        } => match price {
            Price::Priced {
                distance_km,
                tariff,
                ..
            } if reroute_count <= 1 => finish(distance_km, tariff, reroute_count),
            _ => InvalidStep,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Input, decide};
    use serde_json::{Value, json};

    fn run(action: Value) -> Value {
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let actual = decide(serde_cbor::from_slice(&bytes).unwrap());
        let direct = decide(serde_json::from_value(action).unwrap());
        let output = serde_json::to_value(actual).unwrap();
        assert_eq!(output, serde_json::to_value(direct).unwrap());
        output
    }

    fn start(chunk: &str, last: bool, legacy: bool, listed: u64, auto: bool) -> Value {
        run(json!({
            "kind":"start","chunk":chunk,"last":last,"legacy":legacy,
            "listed":listed,"auto":auto,"distance_km":21
        }))
    }

    #[test]
    fn blank_kind_precedes_legacy_and_no_path_preserves_direct_terms() {
        assert_eq!(start(" ", false, true, 0, true)["kind"], "next_chunk");
        let blank = start("\u{3000}", true, true, 0, true);
        assert_eq!(blank["note"], "material kind cannot be empty");
        assert_eq!(start(" a ", true, true, 9, true)["kind"], "read_legacy");
        assert_eq!(start("a", true, false, 8, true)["hops"], 8);
        assert_eq!(start("a", true, false, 9, true)["kind"], "denied");
        assert_eq!(start("a", true, false, 0, true)["reroute_count"], 0);
        assert_eq!(
            start(" a ", true, false, 0, false),
            json!({"kind":"direct","distance_km":21,"tariff":0,"reroute_count":0})
        );
    }

    #[test]
    fn list_still_requires_legacy_presence_but_skips_its_tuple() {
        let row = json!({"from":1,"to":2,"distance_km":4,"priority":"urgent"});
        let read = |listed, priority: Option<&str>, row: &Value| {
            run(json!({
                "kind":"legacy","listed":listed,"from":1,"to":2,
                "distance_km":4,"priority":priority,"row":row
            }))
        };
        assert_eq!(read(9, None, &Value::Null)["kind"], "missing_route");
        assert_eq!(read(2, Some("standard"), &row)["hops"], 2);
        let check = |probe: &Value, stored: &str, last| {
            run(json!({
                "kind":"kind","probe":probe,"requested":"ÉCu","stored":stored,"last":last
            }))
        };
        let mismatch = read(0, Some("standard"), &row);
        let next = check(&mismatch["probe"], "Écu", false);
        assert_eq!(next["kind"], "check_kind");
        let rejected = check(&next["probe"], "Écu", true);
        assert_eq!(rejected["kind"], "legacy_tuple_mismatch");
        let valid = read(0, None, &row);
        assert_eq!(check(&valid["probe"], "Écu", true)["hops"], 1);
        let wrong_kind = check(&valid["probe"], "ÉCu", true);
        assert_eq!(wrong_kind["kind"], "legacy_tuple_mismatch");
        let mut longer = row;
        longer["distance_km"] = json!(5);
        let probe = read(0, None, &longer);
        let rejected = check(&probe["probe"], "Écu", true);
        assert_eq!(rejected["kind"], "legacy_tuple_mismatch");
    }

    #[test]
    fn only_request_ascii_bytes_fold_for_explicit_and_search_paths() {
        let check = |probe: &str, stored: &str, last| {
            run(json!({
                "kind":"kind","probe":probe,"requested":"ÉCu","stored":stored,"last":last
            }))
        };
        assert_eq!(check("explicit", "écu", true)["kind"], "denied");
        assert_eq!(check("search", "Écu ", true)["kind"], "next_edge");
        assert_eq!(check("explicit", "Écu", true)["kind"], "check_visited");
        assert_eq!(check("search", "Écu", true)["kind"], "check_capacity");
    }

    #[test]
    fn explicit_disconnection_and_cycles_cannot_trigger_auto_search() {
        for from in [None, Some(2)] {
            let edge = run(json!({"kind":"edge","path":"explicit","current":1,"from":from}));
            assert_eq!(edge["kind"], "denied");
        }
        let visit = |path: &str, next| {
            run(json!({
                "kind":"visited","path":path,"ledger":2,"next":next,"last":false,"searches":0
            }))
        };
        assert_eq!(visit("explicit", 2)["kind"], "denied");
        assert_eq!(visit("search", 2)["kind"], "next_edge");
        assert_eq!(visit("search", 3)["kind"], "check_visited");
        let end = run(json!({"kind":"destination","current":2,"target":3}));
        assert_eq!(end["kind"], "denied");
    }

    #[test]
    fn capacity_checks_have_different_continuations() {
        let check = |path: &str, available, auto, last| {
            run(json!({
                "kind":"capacity","path":path,"available":available,"auto":auto,"last":last
            }))
        };
        assert_eq!(check("search", false, true, false)["kind"], "next_edge");
        assert_eq!(check("search", true, true, true)["kind"], "check_visited");
        assert_eq!(check("explicit", false, true, false)["reroute_count"], 1);
        assert_eq!(check("explicit", false, false, true)["kind"], "denied");
        assert_eq!(check("explicit", true, true, false)["kind"], "check_capacity");
        assert_eq!(check("explicit", true, true, true)["kind"], "price_path");
    }

    #[test]
    fn admitted_frame_can_still_take_a_later_direct_arrival() {
        let frame = |current, searches, hops| {
            run(json!({
                "kind":"frame","current":current,"target":2,"hops":hops,
                "rejected_hops":0,"searches":searches
            }))
        };
        assert_eq!(frame(1, 4095, 7)["kind"], "scan_edges");
        assert_eq!(frame(1, 4095, 8)["kind"], "backtrack");
        assert_eq!(frame(1, 4096, 1)["kind"], "backtrack");
        let sibling = run(json!({
            "kind":"visited","path":"search","ledger":1,"next":2,"last":true,"searches":4096
        }));
        assert_eq!(sibling["searches"], 4097);
        assert_eq!(frame(2, 4097, 8)["kind"], "price_path");
        assert_eq!(frame(2, 0, 0)["kind"], "backtrack");
    }

    #[test]
    fn skip_only_a_complete_ordered_match_of_the_rejected_path() {
        let frame = run(json!({
            "kind":"frame","current":2,"target":2,"hops":2,"rejected_hops":2,"searches":9
        }));
        assert_eq!(frame["kind"], "compare_rejected_id");
        let compare = |outer, last| {
            run(json!({"kind":"rejected_id","outer":outer,"requested":1,"last":last}))
        };
        assert_eq!(compare(1, false)["kind"], "compare_rejected_id");
        assert_eq!(compare(2, false)["kind"], "price_path");
        assert_eq!(compare(1, true)["kind"], "backtrack");
    }

    #[test]
    fn explicit_price_failure_is_terminal_but_search_drops_only_that_candidate() {
        let price = |path: &str| {
            run(json!({
                "kind":"price","path":path,"prior":false,"result":{"kind":"unpriceable"}
            }))
        };
        let none = run(json!({"kind":"best","reroute_count":1,"result":null}));
        assert_eq!(price("explicit"), none);
        assert_eq!(none["note"], "no available logistics path to destination");
        assert_eq!(price("search")["kind"], "backtrack");
    }

    #[test]
    fn distance_limit_applies_only_after_selection() {
        let mut priced = json!({"kind":"priced","distance_km":10001,"tariff":2,"loss":1});
        let probe = run(json!({"kind":"price","path":"search","prior":true,"result":priced}));
        assert_eq!(probe["kind"], "compare");
        let check = |result: &Value| {
            run(json!({"kind":"best","result":result,"reroute_count":1}))
        };
        assert_eq!(check(&priced)["kind"], "excessive_distance");
        priced["distance_km"] = json!(10000);
        assert_eq!(
            check(&priced),
            json!({"kind":"routed","distance_km":10000,"tariff":2,"reroute_count":1})
        );
    }

    #[test]
    fn absent_paid_results_and_intermediate_price_steps_cannot_become_plans() {
        for bad in [
            json!({"kind":"edge","path":"explicit","current":1}),
            json!({"kind":"best","reroute_count":0}),
            json!({"kind":"best","reroute_count":0,"result":{"kind":"read_profile"}}),
            json!({"kind":"best","reroute_count":0,"result":null,"authorized":true}),
        ] {
            assert!(serde_json::from_value::<Input>(bad).is_err());
        }
    }
}
