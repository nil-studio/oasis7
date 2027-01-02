//! Walk two different case orders, then a separate vacant registration.
//! Original string keys order the rows. Certified intervals cover both receipts.
use super::{CENSUS, OPEN, PICK};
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

    let early = json!({"key":7,"organization":5,"dormancy":true,"phase":"notice"});
    let late = json!({"key":2,"organization":5,"dormancy":false,"phase":"protection"});
    let hot = step!(PICK, "check_evidence", {
        "kind":"visit","lane":"hot","organization":5,"first":null,"row":early
    });
    let staged = step!(PICK, "next_case", {
        "kind":"visit","lane":"paged","organization":5,"first":null,"row":late
    });
    let compare = step!(PICK, "compare_keys", {
        "kind":"visit","lane":"paged","organization":5,"first":staged["first"],"row":early
    });
    assert_eq!(compare["first"], late);
    assert_eq!(compare["candidate"], early);
    let selected = step!(PICK, "next_case", {
        "kind":"compare","first":compare["first"],"candidate":compare["candidate"],"precedes":true
    });
    let paged = step!(PICK, "check_evidence", {
        "kind":"visit","lane":"paged","organization":5,"first":selected["first"],"row":null
    });
    assert_eq!(hot, paged);
    assert_eq!(paged["case"], early);

    for lane in ["hot", "paged"] {
        let vacant = step!(PICK, "check_evidence", {
            "kind":"visit","lane":lane,"organization":6,"first":null,"row":null
        });
        assert_eq!(vacant, json!({"kind":"check_evidence","case":null}));
        let mut latest = Value::Null;
        // Two source keys in native order at the same certified tick.
        for (source, tick) in [(9, 10), (1, 10)] {
            let read = step!(PICK, "read_clock", {
                "kind":"activity","through":50000,"latest":latest,
                "row":{"source":source,"world_tick":tick}
            });
            assert_eq!(read["tick"], tick);
            let next = step!(PICK, "next_activity", {
                "kind":"clock","source":read["source"],"latest":read["latest"],
                "clock":5,"covered":true
            });
            latest = next["latest"].clone();
        }
        let end = step!(PICK, "check_window", {
            "kind":"activity","through":50000,"latest":latest,"row":null
        });
        assert_eq!(end["latest"], json!({"clock":5,"source":1}));
        for (clock, expected) in [(43204, "skip"), (43205, "propose")] {
            let window = call(
                CENSUS,
                json!({
                    "kind":"dormancy","clock":clock,"observation_start":3,
                    "latest_activity":end["latest"]["clock"]
                }),
            );
            calls += 1;
            let result = step!(PICK, expected, {
                "kind":"trigger","window":window,"latest":end["latest"]
            });
            if expected == "propose" {
                assert_eq!(result["trigger"], 1);
                step!(OPEN, "read_current_clock", {
                    "kind":"trigger","actual":result["trigger"],"expected":1
                });
                let denied = step!(OPEN, "denied", {
                    "kind":"trigger","actual":result["trigger"],"expected":9
                });
                assert_eq!(denied["reason"], "organization_activity_trigger_stale");
            }
        }
    }
    assert_eq!(calls, 29);
}
