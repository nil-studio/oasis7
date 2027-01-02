//! Private route probes with the original amount (4) and fee per unit (1).
//! The host supplies ordered graph cursors and the latest capacity verdict.
//! Requested B is connected but blocked on its second edge. The two other
//! arrivals have identical costs, so the first differing outer ID decides.
use super::{FEASIBLE, PATH_PRICE};
use serde_json::{Value, json};

pub(super) fn check(call: &mut impl FnMut(&str, Value) -> Value) {
    let mut calls = 0;
    macro_rules! step {
        ($id:ident, $kind:expr, $action:tt) => {{
            let result = call($id, json!($action));
            assert_eq!(result["kind"], $kind, "{}: {}", $id, result);
            calls += 1;
            result
        }};
    }

    let request = step!(FEASIBLE, "read_requested", {
        "kind":"start","chunk":" InGot ","last":true,"legacy":false,
        "listed":2,"auto":true,"distance_km":0
    });
    assert_eq!(request["hops"], 2);
    let mut searches = 0_u64;
    macro_rules! path {
        ($path:literal, $mid:expr) => {{
            let path = $path;
            let search = path == "search";
            let mut arrived = false;
            for (from, next) in [(1, $mid), ($mid, 4)] {
                let read = step!(FEASIBLE, "check_kind", {
                    "kind":"edge","path":path,"current":from,"from":from
                });
                let expected = if search { "check_capacity" } else { "check_visited" };
                step!(FEASIBLE, expected, {
                    "kind":"kind","probe":read["probe"],"requested":"InGot",
                    "stored":"ingot","last":true
                });
                if search {
                    let available = from != 2;
                    let next_step = if available { "check_visited" } else { "next_edge" };
                    let capacity = step!(FEASIBLE, next_step, {
                        "kind":"capacity","path":path,"available":available,"auto":true,"last":false
                    });
                    if capacity["kind"] == "next_edge" {
                        break;
                    }
                }
                if from != 1 {
                    step!(FEASIBLE, "check_visited", {
                        "kind":"visited","path":path,"ledger":1,"next":next,
                        "last":false,"searches":searches
                    });
                }
                let pushed = step!(FEASIBLE, "extend", {
                    "kind":"visited","path":path,"ledger":from,"next":next,
                    "last":true,"searches":searches
                });
                searches = pushed["searches"].as_u64().unwrap();
                arrived = next == 4;
                if search {
                    let expected = if arrived { "compare_rejected_id" } else { "scan_edges" };
                    let hops = if arrived { 2 } else { 1 };
                    step!(FEASIBLE, expected, {
                        "kind":"frame","current":next,"target":4,"searches":searches,
                        "hops":hops,"rejected_hops":request["hops"]
                    });
                }
            }
            arrived
        }};
    }

    assert!(path!("explicit", 2));
    step!(FEASIBLE, "check_capacity", {"kind":"destination","current":4,"target":4});
    step!(FEASIBLE, "check_capacity", {
        "kind":"capacity","path":"explicit","available":true,"auto":true,"last":false
    });
    let reroute = step!(FEASIBLE, "begin_search", {
        "kind":"capacity","path":"explicit","available":false,"auto":true,"last":true
    });
    assert_eq!(reroute["reroute_count"], 1);
    step!(FEASIBLE, "scan_edges", {
        "kind":"frame","current":1,"target":4,"searches":searches,"hops":0,
        "rejected_hops":request["hops"]
    });

    let mut best = Value::Null;
    let mut first = "";
    for (mid, id, outer) in [(3, "a-first", 11), (2, "b-first", 12), (5, "c-first", 13)] {
        if !path!("search", mid) {
            assert_eq!(id, "b-first");
            continue;
        }
        step!(FEASIBLE, "price_path", {
            "kind":"rejected_id","outer":outer,"requested":12,"last":false
        });
        let first_edge = step!(PATH_PRICE, "next_segment", {
            "kind":"segment","distance_km":0,"tariff":0,"segment_km":100,
            "tariff_per_unit":1,"amount":4,"last":false
        });
        let both = step!(PATH_PRICE, "read_profile", {
            "kind":"segment","distance_km":first_edge["distance_km"],"tariff":first_edge["tariff"],
            "segment_km":100,"tariff_per_unit":1,"amount":4,"last":true
        });
        let cost = step!(PATH_PRICE, "priced", {
            "kind":"profile","distance_km":both["distance_km"],"tariff":both["tariff"],
            "amount":4,"loss_bps":5
        });
        let prior = !best.is_null();
        let expected = if prior { "compare" } else { "take" };
        let choice = step!(FEASIBLE, expected, {
            "kind":"price","path":"search","prior":prior,"result":cost
        });
        if choice["kind"] == "take" {
            best = cost;
            first = id;
            continue;
        }
        let rank = |p: &Value| {
            json!({"distance_km":p["distance_km"],"tariff":p["tariff"],"loss":p["loss"],"hops":2})
        };
        step!(PATH_PRICE, "read_id", {
            "kind":"compare","candidate":rank(&cost),"prior":rank(&best)
        });
        let order = call(
            PATH_PRICE,
            json!({"kind":"compare_id","candidate":id,"prior":first,"last":false}),
        );
        calls += 1;
        match order["kind"].as_str() {
            Some("keep") => {}
            Some("replace") => {
                best = cost;
                first = id;
            }
            _ => panic!("expected an outer-key tiebreak, got {order}"),
        }
    }
    assert_eq!(searches, 5);
    assert_eq!(first, "a-first");
    let plan = step!(FEASIBLE, "routed", {
        "kind":"best","reroute_count":reroute["reroute_count"],"result":best
    });
    assert_eq!(
        plan,
        json!({"kind":"routed","distance_km":200,"tariff":8,"reroute_count":1})
    );

    // A price failure on an available explicit route does not allow a retry.
    let overflow = step!(PATH_PRICE, "unpriceable", {
        "kind":"segment","distance_km":0,"tariff":0,"segment_km":1,
        "tariff_per_unit":i64::MAX,"amount":4,"last":true
    });
    let denied = step!(FEASIBLE, "denied", {
        "kind":"price","path":"explicit","prior":false,"result":overflow
    });
    assert_eq!(denied["note"], "no available logistics path to destination");
    assert_eq!(calls, 57);
}
