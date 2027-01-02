//! Isolated admission. Signature checks, digest binding, storage, allocation
//! and the scheduler disposition are fixtures. The wake is not yet due.
use super::{ADMISSION, BUDGET, CONDITIONS};
use serde_json::{Value, json};

pub(super) fn check(mut call: impl FnMut(&str, Value) -> Value) {
    let scheduled = call(
        CONDITIONS,
        json!({
            "kind":"schedule","row":{"index":0,"total":1},"now":9,
            "derived":null,"at":12
        }),
    );
    assert_eq!(scheduled["kind"], "scheduled");
    assert_eq!(scheduled["next_wake_tick"], 12);
    let mut proposal = json!({
        "kind":"proposal","now":9,"remaining":5,"unit":"steps",
        "next_wake_tick":11,"derived":scheduled["next_wake_tick"],"valid_until_tick":15,
        "fields":{
            "world_id":"w","branch_id":"main","finality_status":"pending",
            "runtime_manifest_hash":"h","agent_id":"a","agent_session_id":"s",
            "agent_turn_id":"t","decision_request_id":"r","origin_turn_id":"o",
            "origin_request_digest":"d","continuation_proposal_id":"p",
            "proposal_digest":"pd","precondition_digest":"pc"
        }
    });
    let mismatch = call(ADMISSION, proposal.clone());
    assert_eq!(mismatch["kind"], "continuation_proposal_invalid");
    proposal["next_wake_tick"] = Value::Null;
    let admit = call(ADMISSION, proposal);
    assert_eq!(
        admit,
        json!({"kind":"read_continuations","next_wake_tick":12,"remaining":5})
    );

    // Handles 1..=6 name a, s, t, r, d, p. The request has a new digest.
    let key = [1, 2, 3, 4];
    let registered = call(
        ADMISSION,
        json!({
            "kind":"turn","key":key,"digest":5,
            "row":{"event_kind":"TurnStarted","key":key,"digests":[9,5]}
        }),
    );
    assert_eq!(registered["kind"], "turn_registered");
    let ids = call(
        ADMISSION,
        json!({"kind":"proposal_id","id":6,"allow_existing_budget_chain":false,"row":null}),
    );
    assert_eq!(ids["kind"], "scan_chains");
    let chain = call(ADMISSION, json!({"kind":"chain","key":key,"row":null}));
    assert_eq!(chain["kind"], "allocate_ids");
    let sequence = call(
        ADMISSION,
        json!({"kind":"sequence","agent":key[0],"maximum":0,"row":null}),
    );
    assert_eq!(sequence, json!({"kind":"build_scheduled","wake_seq":1}));
    let wake = call(
        ADMISSION,
        json!({
            "kind":"prepare","now":9,"wake_seq":sequence["wake_seq"],
            "next_wake_tick":admit["next_wake_tick"],"max_starvation_ticks":6,
            "initial_priority":0
        }),
    );
    assert_eq!(
        wake,
        json!({
            "kind":"enqueue","next_wake_tick":12,"eligible_since_tick":9,
            "starvation_deadline_tick":15,"initial_priority":0,"wake_seq":1,
            "retry_seq":0,"status":"pending","pending_reason":"capacity_available"
        })
    );
    // The scheduler reports backpressure, independently of initial status.
    let queued = call(BUDGET, json!({"kind":"enqueued","disposition":"pending"}));
    assert_eq!(queued["kind"], "mark_pending");
}
