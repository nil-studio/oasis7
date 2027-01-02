//! Private membership probes. Between action protection and the war
//! probe the fixture assumes successful operator, target and roster reads.
//! A staged Enable for org 1 starts with members 2 and 3. The exact
//! original join of 4 recurs after a leave. The journal entry and the
//! ordinary roster edits are separate from this history-only result.
use super::{ALLIANCE, MEMBERSHIP, PROTECT};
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

    macro_rules! protect {
        ($path:expr, $point:expr, $subject:expr) => {{
            step!(PROTECT, "next_case", {
                "kind":"start","path":$path,"point":$point,"subject":$subject,"has_rules":true
            });
            let legacy = step!(PROTECT, "next_legacy", {
                "kind":"case","path":$path,"point":$point,"id":1,"row":null
            });
            step!(PROTECT, "clear", {
                "kind":"legacy","scan":legacy["scan"],"subject":$subject,"id":1,"row":null
            });
        }};
    }
    macro_rules! begin {
        ($path:expr, $subject:expr, $now:expr) => {{
            protect!($path, "event", $subject);
            step!(MEMBERSHIP, "read_registration", {
                "kind":"start","path":$path,"subject":$subject,"member_empty":false,"now":$now
            });
            step!(MEMBERSHIP, "hash_event", {"kind":"registration","found":true});
            let read = step!(MEMBERSHIP, "read_history", {
                "kind":"digest","path":$path,"now":$now,
                "member_empty":false,"reference_empty":false
            });
            assert_eq!(read["staged"], $path == "paged");
        }};
    }

    let mut edits: Vec<Value> = Vec::new();
    for (now, subject, event_ref, result) in [
        (5, "join", 11, "join"),
        (6, "leave", 12, "leave"),
        (7, "join", 11, "unchanged"),
    ] {
        protect!("paged", "action", subject);
        let war = json!({"kind":"war","change":subject,"active":false});
        let next = call(ALLIANCE, war);
        calls += 1;
        let (kind, count) = match next["kind"].as_str() {
            Some("read_join_count") if subject == "join" => ("join_count", 2),
            Some("read_leave_count") if subject == "leave" => ("leave_count", 3),
            _ => panic!("unexpected alliance count probe {next}"),
        };
        step!(ALLIANCE, "admit", {"kind":kind,"count":count});

        begin!("paged", subject, now);
        step!(MEMBERSHIP, "next_initial", {
            "kind":"previous","organization":1,"row":{"organization":1,"enable":true}
        });
        for member in [2, 3] {
            step!(MEMBERSHIP, "next_initial", {"kind":"initial","member":4,"current":member});
        }
        let mut state = step!(MEMBERSHIP, "next_prior", {
            "kind":"initial","member":4,"current":null
        });
        for edit in &edits {
            let read = step!(MEMBERSHIP, "read_change", {
                "kind":"prior","view":state["view"],"organization":1,"member":4,
                "row":{"organization":1,"member":4}
            });
            state = step!(MEMBERSHIP, "next_prior", {
                "kind":"change","view":read["view"],"event_ref":event_ref,"change":edit
            });
        }
        let finish = step!(MEMBERSHIP, "finish", {
            "kind":"prior","view":state["view"],"organization":1,"member":4,"row":null
        });
        let edit = step!(MEMBERSHIP, result, {
            "kind":"finish","view":finish["view"],"subject":subject,
            "now":now,"event_ref":event_ref
        });
        if edit["kind"] == "unchanged" {
            let closed = json!({"present":true,"open":false,"found":true});
            assert_eq!(finish["view"], closed);
        } else {
            edits.push(edit);
        }
    }
    assert_eq!(edits[0], json!({"kind":"join","joined":5,"event_ref":11}));
    assert_eq!(edits[1], json!({"kind":"leave","left":6}));

    // Replay the third original against the installed first two edits.
    // No action admission or staged prefix is consulted on Hot replay.
    begin!("hot", "join", 7);
    let tail = step!(MEMBERSHIP, "next_reference", {
        "kind":"tail","path":"hot","history":{"kind":"last","left":edits[1]["left"]}
    });
    let hit = step!(MEMBERSHIP, "finish", {
        "kind":"reference","path":"hot","open":tail["open"],"event_ref":11,
        "current":edits[0]["event_ref"]
    });
    step!(MEMBERSHIP, "unchanged", {
        "kind":"finish","view":hit["view"],"subject":"join","now":7,"event_ref":11
    });
    assert_eq!(calls, 66);
}
