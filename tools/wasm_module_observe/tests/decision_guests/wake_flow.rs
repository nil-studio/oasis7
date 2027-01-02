//! Same-frame samples for the inner debit path after owner/context checks.
//! Root and digest handles, binding validation and the reread are fixtures.
use super::{BUDGET, CONDITIONS, REVALIDATE};
use serde_json::{Value, json};

pub(super) fn check(mut call: impl FnMut(&str, Value) -> Value) {
    for (at, saved, allowed) in [(9, 6, true), (9, 5, false), (10, 6, false)] {
        let start = call(BUDGET, json!({"kind":"start_consume","spent":2}));
        assert_eq!(start["kind"], "read_continuation");
        let deadline = json!({"kind":"clock","now":9,"valid_until":9});
        let clock = call(REVALIDATE, deadline);
        assert_eq!(clock["kind"], "evaluate_conditions");
        let evaluation = call(
            CONDITIONS,
            json!({
                "kind":"evaluate","row":{"index":0,"total":1},"prior":"ready",
                "check":{"kind":"clock","tick":9,"at":at}
            }),
        );
        assert_eq!(evaluation["kind"], "verdict");
        let mut next = call(
            REVALIDATE,
            json!({"kind":"evaluated","status":evaluation["status"]}),
        );
        if next["kind"] == "read_epoch" {
            let mut check = |input, expected: &str| {
                let response = call(REVALIDATE, input);
                assert_eq!(response["kind"], expected);
            };
            let epoch = json!({"kind":"epoch","continuation":2,"current":2});
            check(epoch, "read_selection");
            check(json!({"kind":"selection","found":true}), "compute_head");
            let head = json!({"kind":"head","current":4,"selected":4});
            check(head, "read_tick");
            let tick = json!({"kind":"tick","live":9,"selected":9});
            check(tick, "read_evaluation_digest");
            let digest = json!({"kind":"evaluation_digest","live":7,"selected":7});
            check(digest, "read_conditions_digest");
            next = call(
                REVALIDATE,
                json!({"kind":"conditions_digest","live":6,"selected":saved}),
            );
        }
        if next["kind"] == "recheck_binding" {
            assert!(allowed);
            let debit = call(
                BUDGET,
                json!({
                    "kind":"consume","status":"pending","remaining":5,
                    "spent":2,"next_wake_tick":11
                }),
            );
            let expected = json!({
                "kind":"requeue","enter_waking":true,"remaining":3,"next_wake_tick":11
            });
            assert_eq!(debit, expected);
        } else {
            assert!(!allowed);
            let expected = json!({
                "kind":"terminate","status":"rejected","reason":"cognition_wake_evidence_stale"
            });
            assert_eq!(next, expected);
        }
    }
}
