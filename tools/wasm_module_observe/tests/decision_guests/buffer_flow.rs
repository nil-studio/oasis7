//! Private Hot fixture, one capped slag key (9), no pending jobs. The host
//! binds real IDs, pays reads, applies events and publishes atomically. Short
//! stock deliberately exercises preflight after an earlier successful move.
use super::{BUFFER, CONTAINER};
use serde_json::{Value, json};

pub(super) fn check(mut call: impl FnMut(&str, Value) -> Value) {
    let mut calls = 0;
    let mut publications = 0;
    macro_rules! step {
        ($id:ident, $kind:expr, $action:tt) => {{
            let result = call($id, json!($action));
            assert_eq!(result["kind"], $kind, "{}: {}", $id, result);
            calls += 1;
            if result["kind"] == "publish_registry" {
                publications += 1;
            }
            result
        }};
    }

    let rows = [(11_u64, 2_i64), (12, 4), (13, 3), (14, 1)];
    let mut held = std::collections::BTreeMap::from(rows);
    let probe = step!(BUFFER, "probe_ledger", {
        "kind":"trigger","event":{"kind":"material_transferred","from":7}
    });
    assert_eq!(probe["ledger"], 7);
    step!(BUFFER, "collect_factories", {
        "kind":"probe","ledger":probe["ledger"],"output":7
    });
    let mut factories = std::collections::BTreeSet::new();
    for _ in held.keys() {
        let row = step!(BUFFER, "include_factory", {
            "kind":"collect","ledger":probe["ledger"],"row":[7,3]
        });
        factories.insert(row["factory"].as_u64().unwrap());
    }
    step!(BUFFER, "drain_factories", {
        "kind":"collect","ledger":probe["ledger"],"row":null
    });
    assert_eq!(factories.len(), 1);
    let factory = factories.pop_first().unwrap();
    let mut jobs = Vec::new();
    for id in held.keys() {
        let take = step!(BUFFER, "include_job", {
            "kind":"jobs","factory":factory,"any":!jobs.is_empty(),"row":[id,3]
        });
        jobs.push(take["job"].as_u64().unwrap());
    }
    step!(BUFFER, "read_builder", {
        "kind":"jobs","factory":factory,"any":!jobs.is_empty(),"row":null
    });
    let builder = step!(BUFFER, "use_builder", {"kind":"builder","builder":5});
    assert_eq!(builder["agent"], 5);

    let (mut stock, mut output) = (3_i64, 3_i64);
    let mut released = Vec::new();
    let mut destinations = Vec::new();
    for id in jobs {
        let request = step!(BUFFER, "container", {
            "kind":"next","job":id,"released":!released.is_empty()
        });
        assert_eq!(request["job"], id);
        let amount = held[&id];
        let mode = &request["mode"];
        step!(CONTAINER, "read_spec", {"kind":"registry","decoded":true});
        step!(CONTAINER, "read_factory", {"kind":"spec","found":true});
        step!(CONTAINER, "scan_plan", {"kind":"factory","found":true});
        let stack = step!(CONTAINER, "read_aggregate", {
            "kind":"stack","planned":true,"amount":amount,"blank":false
        });
        let plan = step!(CONTAINER, "store", {
            "kind":"add","prior":0,"units":stack["units"]
        });
        step!(CONTAINER, "scan_pending", {"kind":"plans","empty":false});
        step!(CONTAINER, "scan_tracked", {"kind":"pending_end","mode":mode});
        step!(CONTAINER, "track", {
            "kind":"settled","amount":output,"explicit":true,
            "input":6,"output":7,"material":"slag"
        });
        let amounts = json!({"settled":output,"reserved":0,"planned":plan["total"]});
        let counted = step!(CONTAINER, "counted", {
            "kind":"count","distinct":0,"amounts":amounts
        });
        let limit = step!(CONTAINER, "read_amounts", {"kind":"capacity","limit":8});
        let expected = if id == 12 { "full" } else { "skip" };
        let check = step!(CONTAINER, expected, {
            "kind":"check","key":9,"amounts":amounts,"limit":limit["limit"],
            "distinct":counted["distinct"],"slots":1
        });
        if check["kind"] == "full" {
            // Job 12 would have fitted before job 11 credited two units.
            assert_eq!(check["current_output"], 5);
            assert_eq!(check["shortfall_capacity"], 1);
            step!(BUFFER, "next_job", {"kind":"capacity","mode":mode,"result":check});
            continue;
        }
        let fits = step!(CONTAINER, "fits", {
            "kind":"slots","distinct":counted["distinct"],"slots":1
        });
        step!(BUFFER, "aggregate_held", {"kind":"capacity","mode":mode,"result":fits});
        let read = step!(BUFFER, "read_total", {
            "kind":"stack","batch":"release","row":{"key":9,"amount":amount},"blank":false
        });
        let total = step!(BUFFER, "store", {
            "kind":"add","batch":"release","row":read["row"],"prior":0
        });
        step!(BUFFER, "preflight", {"kind":"end","batch":"release","empty":false});
        let source = step!(BUFFER, "read_buffer", {"kind":"check","row":total["row"]});
        let expected = if id == 13 {
            "next_job"
        } else {
            "read_destination"
        };
        let dest = step!(BUFFER, expected, {
            "kind":"buffer","row":source["row"],"available":stock
        });
        if dest["kind"] == "next_job" {
            assert_eq!(stock, 1);
            continue;
        }
        destinations.push((id, output));
        step!(BUFFER, "next_key", {"kind":"destination","row":dest["row"],"before":output});
        step!(BUFFER, "start_transfers", {"kind":"check","row":null});
        let movement = step!(BUFFER, "move", {
            "kind":"transfer","batch":"release","job":request["job"],"row":total["row"]
        });
        assert_eq!(movement["tag"], "release");
        assert_eq!(movement["row"], json!({"key":9,"amount":amount}));
        let units = movement["row"]["amount"].as_i64().unwrap();
        stock -= units;
        output += units;
        let remove = step!(BUFFER, "remove", {
            "kind":"transfer","batch":movement["tag"],"job":movement["job"],"row":null
        });
        let removed = remove["job"].as_u64().unwrap();
        assert_eq!(held.remove(&removed), Some(amount));
        released.push(removed);
    }
    assert_eq!(destinations, [(11, 3), (14, 5)]);
    assert_eq!(released, [11, 14]);
    assert_eq!((stock, output), (0, 6));
    assert_eq!(held.into_keys().collect::<Vec<_>>(), [12, 13]);
    step!(BUFFER, "publish_registry", {
        "kind":"next","job":null,"released":!released.is_empty()
    });
    assert_eq!(publications, 1);
    assert_eq!(calls, 92);
}
