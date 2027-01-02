//! Independent private snapshots. The host pins the same request, reads
//! the ledger in order, and owns authorization, metering and persistence.
//! Actual event progress and original-request reconciliation deliberately
//! use different deltas. Never run both mutations on the same submission.
use super::{HANDOFF, RECONCILE, SETTLE};
use serde_json::{Value, json};

pub(super) fn check(mut call: impl FnMut(&str, Value) -> Value) {
    let mut calls = 0;
    let mut step = |id: &str, kind: &str, action: Value| {
        let result = call(id, action);
        assert_eq!(result["kind"], kind, "{id}: {result}");
        calls += 1;
        result
    };
    let last = json!({"request":9,"planned":7,"disposition":"pending"});
    let settle = |outcome: &Value, seq: &Value| {
        json!({
            "kind":"settle","last":last,"request":9,"active":true,"revision":2,
            "reserved":7,"settled":5,"cap":12,"tick":12,"seq":seq,"outcome":outcome
        })
    };
    let report = |result: &Value| {
        json!({
            "kind":"report","request":9,"last_request":result["request"],
            "reserved":result["reserved"],"settled":result["settled"]
        })
    };

    // Actual commit. Read event IDs first, then fold the transit event.
    step(
        SETTLE,
        "read_policy_id",
        json!({"kind":"begin","decision":true}),
    );
    step(
        SETTLE,
        "read_policy",
        json!({"kind":"commit","policy":true,"applied":true}),
    );
    let policy = json!({"kind":"policy","found":true});
    step(SETTLE, "read_last", policy);
    step(
        SETTLE,
        "scan_ids",
        json!({"kind":"last","request":9,"last":last["request"]}),
    );
    let id = json!({"kind":"id","maximum":null,"id":14});
    let ids = step(SETTLE, "next_id", id);
    let start = step(
        SETTLE,
        "next_event",
        json!({
            "kind":"end_ids","maximum":ids["maximum"],"fallback":20,"applied":true,
            "cycles":false,"planned":last["planned"],"target":3
        }),
    );
    let transit = json!({
        "kind":"transit","material":3,"amount":8,"distance_km":1,"loss_bps":2500
    });
    let loss = step(
        SETTLE,
        "loss",
        json!({"kind":"event","fold":start["fold"],"row":transit}),
    );
    let incoming = step(HANDOFF, "read_destination", loss["action"].clone());
    assert_eq!(incoming["incoming"], 6);
    let net = step(
        SETTLE,
        "next_event",
        json!({"kind":"net","fold":loss["fold"],"amount":transit["amount"],"result":incoming}),
    );
    let actual = step(
        SETTLE,
        "ready",
        json!({"kind":"event","fold":net["fold"],"row":null}),
    );
    assert_eq!(actual, json!({"kind":"ready","seq":14,"delta":6}));
    let outcome = json!({"kind":"applied","receipt":21,"delta":actual["delta"]});
    let result = step(SETTLE, "settled_policy", settle(&outcome, &actual["seq"]));
    assert_eq!(result["settled"], 11);
    assert_eq!(result["reserved"], 0);
    assert_eq!(result["status"], "preserve");
    assert!(result["event"].is_null());

    // Reconciliation uses the first matching commit. A receipt can be visible
    // during staging. A keyed miss falls back to the first matching value.
    let receipt = json!({"commit":4,"receipt":21,"disposition":"applied","reason":null});
    for staged in [true, false] {
        let receipt_key = if staged { 21 } else { 22 };
        let commit = step(
            RECONCILE,
            "read_staged",
            json!({
                "kind":"commit","request":9,
                "row":{"request":9,"commit":4,"status":"other","receipt":receipt_key}
            }),
        );
        let lookup = step(
            RECONCILE,
            "read_receipt",
            json!({
                "kind":"staged","commit":commit["commit"],"status":commit["status"],
                "receipt":commit["receipt"],"present":staged
            }),
        );
        assert_eq!(lookup["receipt"], receipt_key);
        let expected = if staged {
            "inspect_last"
        } else {
            "scan_receipts"
        };
        let direct = step(
            RECONCILE,
            expected,
            json!({"kind":"by_id","lookup":lookup["lookup"],"receipt":staged.then_some(&receipt)}),
        );
        let found = if staged {
            direct
        } else {
            let mut other = receipt.clone();
            other["commit"] = json!(5);
            let scan = step(
                RECONCILE,
                "scan_receipts",
                json!({"kind":"scan","lookup":direct["lookup"],"row":other}),
            );
            step(
                RECONCILE,
                "inspect_last",
                json!({"kind":"scan","lookup":scan["lookup"],"row":receipt}),
            )
        };
        let result = step(
            RECONCILE,
            if staged { "report_only" } else { "settle" },
            json!({
                "kind":"resolve","request":9,"last":last,"evidence":found["evidence"],
                "reasons":[31,32,33]
            }),
        );
        assert_eq!(result["authority"]["receipt"], 21);
        if staged {
            assert!(result.get("outcome").is_none());
            continue;
        }
        assert_eq!(result["outcome"]["delta"], 7);
        let updated = step(
            SETTLE,
            "settled_policy",
            settle(&result["outcome"], &json!(20)),
        );
        assert_eq!(updated["settled"], 12);
        assert_eq!(updated["reserved"], 0);
        assert_eq!(updated["event"]["kind"], "completed");
        let end = step(RECONCILE, "report", report(&updated));
        assert_eq!(end["copy_disposition"], true);
        assert_eq!(end["committed_progress"], 12);
    }
    assert_eq!(calls, 23);
}
