//! Two private owner snapshots. The host binds a single visible card after
//! fleet ordering and a verified post-ack recipe dispatch in each. Identity,
//! history completeness and dispatch evidence stay on that snapshot. No
//! grants, policy writes, acknowledgment writes or ledger changes.
use super::{HARVEST, INBOX, SETTLE};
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

    step!(HARVEST, "hidden", {"kind":"audience","authorized_owner":false});
    step!(HARVEST, "hidden", {
        "kind":"begin","ack":null,"window":"complete_since_ack","dispatches":0,"relief":1
    });
    step!(HARVEST, "hidden", {
        "kind":"begin","ack":8,"window":"snapshot_fallback_with_gap","dispatches":0,"relief":1
    });

    let policy = step!(SETTLE, "settled_policy", {
        "kind":"settle","last":{"request":9,"disposition":"pending","planned":7},
        "request":9,"active":true,"revision":2,"reserved":7,"settled":5,
        "cap":20,"tick":9,"seq":14,"outcome":{"kind":"mark_outcome_unknown"}
    });
    let event = &policy["event"];
    let unknown = step!(INBOX, "reconcile", {
        "kind":"policy","seq":policy["seq"],
        "policy":{"status":policy["status"],"trigger":event["trigger"],
            "cut":event["blocking_cut_seq"],"request":event["blocking_request_id"]},
        "last":{"request":policy["request"],"disposition":policy["disposition"]}
    });
    assert_eq!(unknown["request"], policy["request"]);
    // 40 and 41 identify prior_outcome_unknown and durability_exhausted.
    let prior = step!(INBOX, "admit", {
        "kind":"contract","card":{"target":7,"priority":unknown["priority"],"cut":unknown["cut"]},
        "trigger":40,"unknown_trigger":40,"count":unknown["options"].as_array().unwrap().len(),
        "first":unknown["options"][0],"gap":false,"has_outputs":false
    });
    let cause = step!(INBOX, "read_factory_progress", {
        "kind":"factory","agent":1,"builder":1,"status":"idle","durability":200000,"blocker":null
    });
    assert_eq!(cause["trigger"]["kind"], "durability_exhausted");
    let options = step!(INBOX, "options", {"kind":"factory_options","agent_present":true});
    let repair = step!(INBOX, "admit", {
        "kind":"contract","card":{"target":8,"priority":cause["priority"],"cut":null},
        "trigger":41,"unknown_trigger":40,"count":options["options"].as_array().unwrap().len(),
        "first":options["options"][0],"gap":true,"has_outputs":false
    });

    for (card, window, pivot, deferred) in [
        (prior, "complete_since_ack", "guardrail_saved_asset", true),
        (
            repair,
            "snapshot_fallback_with_gap",
            "steady_batch_completed",
            false,
        ),
    ] {
        let start = step!(INBOX, "selected", {"kind":"start"});
        let top = step!(INBOX, "selected", {
            "kind":"offer","state":start["state"],"incoming":card["card"]
        });
        assert_eq!(top["state"]["total"], 1);
        step!(HARVEST, "read_window", {"kind":"audience","authorized_owner":true});
        let begin = step!(HARVEST, "read_dispatch", {
            "kind":"begin","ack":8,"window":window,"dispatches":1,"relief":0
        });
        let read = step!(HARVEST, "read_total", {"kind":"stack","key":2,"amount":3});
        let stored = step!(HARVEST, "store", {
            "kind":"add","key":read["key"],"amount":read["amount"],"prior":0
        });
        let raw = "recipe_receipt:77";
        let totals = step!(HARVEST, "read_totals", {
            "kind":"dispatch","state":begin["state"],"pivot":pivot,"credit":null
        });
        let stack = step!(HARVEST, "keep_stack", {
            "kind":"total","key":stored["key"],"amount":stored["amount"]
        });
        assert_eq!(stack["key"], 2);
        assert_eq!(stack["amount"], 3);
        let slice = step!(HARVEST, "retain_range", {
            "kind":"trim","cursor":null,"part":raw,"last":true
        });
        let start = slice["start"].as_u64().unwrap() as usize;
        let end = slice["end"].as_u64().unwrap() as usize;
        assert_eq!(&raw[start..end], raw);
        // Key 9 is the exact retained receipt. This dispatch has one row.
        let receipt = step!(HARVEST, "reference_step", {
            "kind":"reference","previous":null,"count":0,"key":9
        });
        assert_eq!(receipt["keep"], true);
        step!(HARVEST, "read_first", {"kind":"safety","authorized_owner":true});
        let expected = if deferred { "order" } else { "read_trigger" };
        let first = step!(HARVEST, expected, {"kind":"first","row":top["state"]["first"]});
        let order = if deferred {
            first
        } else {
            assert_eq!(first["ordinal"], 0);
            step!(HARVEST, "order", {"kind":"trigger","trigger":41,"unknown_trigger":40})
        };
        let header = step!(HARVEST, "header", {
            "kind":"finish","state":totals["state"],"receipt_count":receipt["count"],
            "result":order
        });
        assert_eq!(header["display_priority"], order["display_priority"]);
        assert_eq!(header["yielded_to_safety_reconciliation"], deferred);
        let headline = if deferred { "deferred" } else { "partial" };
        assert_eq!(header["headline"], headline);
        assert_eq!(header["window_completeness"], window);
        assert_eq!(header["receipt_count"], 1);
        assert_eq!(header["last_acknowledged_seq"], 8);
        assert_eq!(header["issues_ledger_reward"], false);
    }
    assert_eq!(calls, 36);
}
