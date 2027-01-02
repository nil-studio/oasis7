//! Private recipe and recycle probes over independent Paged views. The two
//! order versions share a key. Only the staged object is current.
use super::{SERVICE, SLOTS};
use serde_json::{Value, json};

pub(super) fn check(mut call: impl FnMut(&str, Value) -> Value) {
    let mut calls = 0;
    let mut step = |id: &str, expected: &str, input: Value| {
        let result = call(id, input);
        calls += 1;
        assert_eq!(result["kind"], expected, "{id}: {result}");
        result
    };
    for (live, recycle, busy) in [
        (false, false, false),
        (false, true, false),
        (true, true, false),
        (true, false, false),
        (true, false, true),
    ] {
        let retained = json!({"factory":4,"phase":"production_blocked"});
        let mut staged = retained.clone();
        if !live {
            staged["phase"] = json!("other");
        }
        let order = |reserved: &Value, row: &Value| {
            json!({
                "kind":"paged_order","recycle":recycle,"factory":4,
                "reserved":reserved,"row":row
            })
        };
        let mut reserved = json!(0);
        for row in [&retained, &staged] {
            let current = if std::ptr::eq(row, &staged) { 2 } else { 1 };
            let input = order(&reserved, row);
            let next = if current == 2 && !live {
                step(SLOTS, "read_paged_order", input)
            } else {
                let lookup = step(SLOTS, "read_latest", input);
                let probe = json!({
                    "kind":"latest","reserved":lookup["reserved"],"current":current,"latest":2
                });
                step(SLOTS, "read_paged_order", probe)
            };
            reserved = next["reserved"].clone();
            assert_eq!(reserved, u64::from(live && current == 2));
        }
        let end = order(&reserved, &Value::Null);
        if recycle {
            let reservation = step(SLOTS, "reservation", end);
            let expected = if live { "reserved" } else { "proceed" };
            step(SERVICE, expected, reservation);
            continue;
        }
        if !live {
            step(SLOTS, "pass", end);
            continue;
        }
        let pending = step(SLOTS, "read_pending", end);
        // The staged job is terminated. The unrelated base job is active.
        let mut jobs = json!(0);
        for row in [(4, true), (5, false), (4, !busy)] {
            let input = json!({"kind":"pending","factory":4,"jobs":jobs,"row":row});
            jobs = step(SLOTS, "next_pending", input)["jobs"].clone();
        }
        let end = json!({"kind":"pending","factory":4,"jobs":jobs,"row":null});
        let factory = step(SLOTS, "read_paged_factory", end);
        assert_eq!(factory["jobs"], u64::from(busy));

        // Current factory overlay, then the base registry in slot order.
        let input = json!({"kind":"guard_factory","base":1});
        let guard = step(SLOTS, "read_base", input);
        let base = &guard["base"];
        step(SLOTS, "read_presence", json!({"kind":"base","base":base}));
        let present = json!({"kind":"presence","base":base,"present":true});
        step(SLOTS, "decode_registry", present);
        let decoded = json!({"kind":"registry","base":base,"decoded":true});
        step(SLOTS, "read_slot", decoded);
        let rack = |id| {
            json!({
                "kind":"slot","base":base,"factory":4,
                "row":{"rack":true,"active":true,"remaining":1,"factory":id}
            })
        };
        step(SLOTS, "read_slot", rack(5));
        let effective = step(SLOTS, "effective", rack(4));
        assert_eq!(effective["slots"], 2);
        let check = json!({
            "kind":"paged_check","jobs":factory["jobs"],
            "reserved":pending["reserved"],"result":effective
        });
        let expected = if busy { "denied" } else { "pass" };
        let result = step(SLOTS, expected, check);
        if busy {
            assert_eq!(result["reason"], "factory_capacity_reserved_by_agent_order");
        }
    }
    assert_eq!(calls, 47);
}
