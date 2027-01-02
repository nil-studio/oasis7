//! Private journal fixture. The host validates raw IDs, digests and authority,
//! appends each event with both kind fields, and completes the native handoff
//! and publication. No provider I/O. All numbers identifying strings are
//! exact handles. Begin with an in-flight wake and an empty journal snapshot.
use super::{ADMISSION, DISPATCH, RESUME};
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

    let flight = step!(RESUME, "read_continuations", {"kind":"flight","wake":9,"row":[9,8]});
    step!(RESUME, "validate_resume", {
        "kind":"continuation","target":flight["id"],"id":8,"current":false
    });
    step!(RESUME, "scan_terminals", {
        "kind":"lineage","expected":[9,1,6,7,2,3,4],"actual":[9,1,6,7,2,3,4]
    });
    let identity = [1, 2, 3, 4, 5];
    step!(RESUME, "scan_starts", {"kind":"terminal","request":identity,"row":null});
    let start = step!(RESUME, "append_start", {
        "kind":"start","request":identity,"origin":[6,7,8,9],"logical_tick":9,"row":null
    });
    let context = step!(RESUME, "append_context", {
        "kind":"started","request":start["request"],"origin":start["origin"],
        "logical_tick":start["logical_tick"],"context_digest":10
    });
    let request = &context["request"];
    let origin = &context["origin"];
    assert_eq!(start["event_kind"], "TurnStarted");
    assert_eq!(context["event_kind"], "ContextCaptured");
    assert_eq!(context["request"], json!(identity));
    assert_eq!(context["origin"], json!([6, 7, 8, 9]));
    assert_eq!(context["context_digest"], 10);

    // Native append copies event_kind to kind, which Turn reads.
    // Admission checks the original digest. Dispatch checks the resumed one.
    let key = &request.as_array().unwrap()[..4];
    let start_key = &start["request"].as_array().unwrap()[..4];
    let turn = json!({
        "event_kind":start["event_kind"],"key":start_key,
        "digests":[start["request"][4],start["origin"][1]]
    });
    step!(ADMISSION, "turn_registered", {
        "kind":"turn","key":key,"digest":origin[1],"row":turn
    });

    // A duplicate wake after successful replan recovers both continuations
    // and the original wake without appending another event.
    step!(RESUME, "scan_replans", {"kind":"flight","wake":origin[3],"row":null});
    step!(RESUME, "read_old_wake", {
        "kind":"replan","expected":[origin[3],request[0]],"row":["ContinuationReplanned",[9,1]]
    });
    step!(RESUME, "decode_wake_then_continuations", {"kind":"old_wake","present":true});
    let old = step!(RESUME, "scan_old", {"kind":"old_id","id":origin[2]});
    step!(RESUME, "scan_next", {"kind":"old","target":old["id"],"id":8});
    let mut next = key.to_vec();
    next.extend([json!(11), origin[0].clone(), origin[1].clone()]);
    step!(RESUME, "next_proposal", {"kind":"next","expected":next,"row":[1,12,6,13,14,6,7]});
    step!(RESUME, "scan_contexts", {"kind":"next","expected":next,"row":[1,2,3,4,11,6,7]});
    let captured = [1, 2, 3, 4, 5, 10];
    for (event, expected) in [(&start, "next_context"), (&context, "replay")] {
        let mut fields = event["request"].as_array().unwrap().clone();
        fields.push(event["context_digest"].clone());
        step!(RESUME, expected, {
            "kind":"captured","expected":captured,"row":[event["event_kind"],fields]
        });
    }

    // Handoff appended the schedule and replan after the two resume events.
    let mut journal = vec![
        json!({"event_kind":start["event_kind"],"request":start["request"]}),
        json!({"event_kind":context["event_kind"],"request":request}),
        json!({"event_kind":"Other","request":[1,2,3,4,null]}),
        json!({"event_kind":"Other","request":[1,12,6,13,null]}),
    ];
    // Key 15 represents the same eight-byte invocation key on every pass.
    let mut history = Vec::<Value>::new();
    let conflict = "cognition_dispatch_conflict";
    let terminal = "cognition_turn_terminal";
    let cases = [
        (1, "append"),
        (1, "replay"),
        (2, "append"),
        (1, conflict),
        (4, conflict),
        (3, terminal),
    ];
    for (attempt, expected) in cases {
        let registered = step!(ADMISSION, "turn_registered", {
            "kind":"turn","key":key,"digest":request[4],"row":turn
        });
        step!(DISPATCH, "read_invocation", {"kind":"registration","result":registered});
        step!(DISPATCH, "scan_terminals", {
            "kind":"validate","bytes":8,"blank":false,"retry":1,"attempt":attempt
        });
        for row in &journal {
            step!(DISPATCH, "next", {
                "kind":"scan","pass":"terminal","request":request,"row":row
            });
        }
        if expected == terminal {
            let failure = json!({"event_kind":"CognitionTurnFailed","request":request});
            step!(DISPATCH, terminal, {
                "kind":"scan","pass":"terminal","request":request,"row":failure
            });
            continue;
        }
        step!(DISPATCH, "scan_contexts", {
            "kind":"scan","pass":"terminal","request":request,"row":null
        });
        for (index, kind) in ["next", "scan_dispatches"].into_iter().enumerate() {
            step!(DISPATCH, kind, {
                "kind":"scan","pass":"context","request":request,"row":journal[index]
            });
        }
        let mut highest = json!(0);
        for (index, row) in journal.iter().enumerate() {
            let kind = if index < 4 { "next" } else { "read_attempt" };
            step!(DISPATCH, kind, {
                "kind":"scan","pass":"dispatch","request":request,"row":row
            });
            if index < 4 {
                continue;
            }
            let prior = &history[index - 4];
            let seen = step!(DISPATCH, "continue", {
                "kind":"attempt","key":15,"retry":1,"highest":highest,
                "prior_key":prior["provider_invocation_key"],"prior_retry":prior["retry_seq"],
                "prior_attempt":prior["transport_attempt"]
            });
            highest = seen["highest"].clone();
        }
        step!(DISPATCH, "finish", {
            "kind":"scan","pass":"dispatch","request":request,"row":null
        });
        let answer = step!(DISPATCH, expected, {
            "kind":"finish","key":15,"retry":1,"attempt":attempt,"highest":highest,"tick":9
        });
        if expected == "append" {
            assert_eq!(
                answer,
                json!({
                    "kind":"append","event_kind":"RequestDispatched","provider_invocation_key":15,
                    "retry_seq":1,"transport_attempt":attempt,"logical_tick":9,
                    "status":"waiting_provider"
                })
            );
            journal.push(json!({"event_kind":answer["event_kind"],"request":request}));
            history.push(answer);
        }
    }
    assert_eq!(history.len(), 2);
    assert_eq!(calls, 124);
}
