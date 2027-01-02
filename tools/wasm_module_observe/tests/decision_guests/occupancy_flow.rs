use super::{BACKFILL, CLEAR, CONTAINER, OCCUPANCY, SLOTS};
use serde_json::{Value, json};

pub(super) fn check(mut call: impl FnMut(&str, Value) -> Value) {
    let mut calls = 0;
    let mut run = |id: &str, action: Value| {
        calls += 1;
        call(id, action)
    };
    let found = run(OCCUPANCY, json!({"kind":"factory","found":true}));
    assert_eq!(found["kind"], "read_registry");
    let registry = run(OCCUPANCY, json!({"kind":"registry","decoded":true}));
    assert_eq!(registry, json!({"kind":"scan_mounts","use_default":false}));
    let mount = json!({"kind":"factory","id":2});
    let action = json!({"kind":"mount","factory":2,"site":3,"row":mount});
    let mounted = run(OCCUPANCY, action);
    assert_eq!(mounted["kind"], "next_mount");
    assert_eq!(mounted["keep"], true);
    let end = json!({"kind":"mount","factory":2,"site":3,"row":null});
    assert_eq!(run(OCCUPANCY, end)["kind"], "read_spec");

    // One configured key, one held batch, one other factory sharing ledger 7.
    let action = json!({"kind":"held","factory":2,"any":false,"row":2});
    let held = run(OCCUPANCY, action);
    assert_eq!(held["kind"], "next_held");
    assert_eq!(held["keep"], true);
    let end = json!({"kind":"held","factory":2,"any":held["any"],"row":null});
    let pending = run(OCCUPANCY, end);
    assert_eq!(pending["kind"], "scan_pending");
    assert_eq!(pending["tally"], json!({"used":0,"pressure":true}));
    let source = json!({
        "kind":"source","factory":2,"output":7,"row_factory":5,"row_output":7
    });
    assert_eq!(run(CONTAINER, source)["kind"], "scan_stacks");
    let mut aggregate = |amount: i64| {
        let action = json!({"kind":"stack","amount":amount,"planned":false,"blank":false});
        let stack = run(CONTAINER, action);
        assert_eq!(stack["kind"], "read_aggregate");
        let add = json!({"kind":"aggregate","prior":null,"result":stack});
        let stored = run(OCCUPANCY, add);
        assert_eq!(stored["kind"], "store");
        assert_eq!(stored["overflow"], false);
        stored["total"].as_u64().unwrap()
    };
    let in_flight = aggregate(2);
    let buffered = aggregate(1);

    let ledger = json!({"kind":"ledger","world":false,"empty":false});
    let balances = run(OCCUPANCY, ledger);
    assert_eq!(balances["kind"], "scan_balances");
    assert_eq!(balances["use_materials"], false);
    let settled = json!({
        "kind":"settled","amount":10,"explicit":true,"input":6,"output":7,"material":"slag"
    });
    assert_eq!(run(CONTAINER, settled)["kind"], "track");
    let action = json!({
        "kind":"measure","tally":pending["tally"],"spec":true,"limit":13,
        "settled":10,"in_flight":in_flight,"held":buffered
    });
    let measure = run(OCCUPANCY, action);
    assert_eq!(measure["kind"], "compare");
    let head = json!({
        "kind":"compare","settled":measure["settled"],"chunk":"sl",
        "tail":"","raw_prefix":"","last":false
    });
    let cursor = run(CLEAR, head);
    assert_eq!(cursor["kind"], "more_comparison");
    let tail = json!({
        "kind":"compare","settled":measure["settled"],"chunk":"ag",
        "tail":cursor["tail"],"raw_prefix":cursor["raw_prefix"],"last":true
    });
    let comparison = run(CLEAR, tail);
    assert_eq!(comparison["kind"], "comparison");
    let action = json!({
        "kind":"compared","projection":measure["projection"],"result":comparison
    });
    let projected = run(OCCUPANCY, action);
    assert_eq!(projected["kind"], "project");
    assert_eq!(projected["clear"], 10);
    let route = json!({"kind":"quote","base":8,"requested":2});
    assert_eq!(projected["route"], route);

    // Insufficient electricity blocks clearing, but the independent route
    // quote must still run against the same ten settled units of slag.
    let quote = json!({
        "kind":"quote","electricity":4,"stock":10,"amount":projected["clear"],
        "tail":"","chunk":"slag","last":true
    });
    let check = run(CLEAR, quote);
    assert_eq!(check["kind"], "check_scope");
    let scope = json!({"kind":"scope","quote":check["quote"],"allowed":true});
    let clearance = run(CLEAR, scope);
    assert_eq!(clearance["kind"], "quoted");
    assert_eq!(clearance["quote"]["electricity_cost"], 5);
    assert_eq!(clearance["blocking"], "insufficient_electricity");
    assert!(clearance["electricity_after"].is_null());

    let start = run(BACKFILL, projected["route"].clone());
    assert_eq!(start["kind"], "read_quote_agent");
    let cost = &start["cost"];
    assert_eq!(cost, &json!({"base":8,"offset":2,"slag":8,"net":6}));
    let agent = json!({
        "kind":"quote_agent","cost":cost,"present":true,"target":"route_prep",
        "consume":1,"agent_ledger":1
    });
    assert_eq!(run(BACKFILL, agent)["kind"], "read_scopes");
    let scopes = json!({
        "kind":"scopes","cost":cost,"locations":[4,4,4],"available":[10,6]
    });
    let route_quote = run(BACKFILL, scopes);
    assert_eq!(route_quote, json!({"kind":"quoted","cost":cost}));
    let expected = json!({
        "is_byproduct":true,"settled_amount":10,"in_flight_reserved_amount":2,
        "buffer_held_amount":1,"committed_total":13,"capacity_limit":13,
        "remaining_capacity":0,"saturated":true
    });
    assert_eq!(projected["entry"], expected);
    assert_eq!(projected["tally"], json!({"used":1,"pressure":true}));

    let finish = json!({"kind":"finish","factory":2,"tally":projected["tally"],"slots":2});
    let view = run(OCCUPANCY, finish);
    assert_eq!(view["kind"], "read_recipe_slots");
    assert_eq!(view["factory"], 2);
    assert_eq!(view["distinct_slots_used"], 1);
    assert_eq!(view["is_backpressured"], true);

    // The effective count comes from a fresh lookup, never from mount.keep.
    let base = run(SLOTS, json!({"kind":"base","base":1}));
    assert_eq!(base["kind"], "read_presence");
    let presence = json!({"kind":"presence","base":1,"present":true});
    assert_eq!(run(SLOTS, presence)["kind"], "decode_registry");
    let registry = json!({"kind":"registry","base":1,"decoded":true});
    assert_eq!(run(SLOTS, registry)["kind"], "read_slot");
    let action = json!({
        "kind":"slot","base":1,"factory":view["factory"],
        "row":{"rack":true,"active":true,"remaining":1,"factory":2}
    });
    let effective = run(SLOTS, action);
    assert_eq!(effective, json!({"kind":"effective","slots":2}));
    assert_eq!(calls, 27);
}
