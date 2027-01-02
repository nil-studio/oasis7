//! Private wake resume. Bind all steps and cursors to one paid transaction.
//! The host authenticates, decodes and validates native records, assigns
//! injective handles to whole strings and digests (including empty and zero),
//! appends journal events in order and owns all persistence. Abort on read,
//! transport or validation errors. Null rows denote iterator exhaustion,
//! null event fields mean missing or mistyped strings. Use Other for absent
//! or unknown event kinds. Missing/non-array journal events mean no rows.
//!
//! Flight rows: [wake, continuation]. Use the first match in each scan.
//! If current context is supplied validate it first, then compare baseline,
//! goal, policy and precondition. A present null registry entry has four
//! missing fields. ValidateResume uses the original typed resume validator.
//! Lineage compares wake, agent, origin turn/digest and session/turn/request:
//! expected from caller, proposal, resume respectively, actual from the
//! continuation (first four) and proposal (last three).
//!
//! Request: [agent, session, turn, decision request, request digest].
//! Origin: [origin turn, origin request digest, continuation, wake].
//! Scan terminals before restarting forward for the first TurnStarted.
//! Read its origin only on a hit. On a miss bind Started to a successful
//! TurnStarted append. After ContextCaptured append or Handoff, run the
//! native replan handoff including live revalidation. Publish on success.
//! Only handoff failures compare full cognition JSON by structural equality.
//! If changed, persist the transaction first (persistence errors win), then
//! publish and return the original error. Earlier errors discard staging.
//!
//! Only an exhausted flight scan enters replay. Scan backwards by [wake,
//! agent]. Never fall back beyond the first match. Decode a present wake
//! (including JSON null) then all typed continuations before checking the
//! old ID. Restart from the front for Next: agent, resume session/turn/
//! request, proposal digest, origin turn and origin request digest. Scan
//! journal forward for Request plus context digest. Replay the pinned old
//! wake, old continuation and first matching next continuation verbatim.
//! Replay bypasses current context, resume validation, handoff and writes.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize)]
pub enum Event {
    CognitionTurnFailed,
    CognitionTurnCancelled,
    CognitionTurnCompleted,
    TurnStarted,
    ContinuationReplanned,
    ContextCaptured,
    Other,
}

impl Event {
    fn terminal(self) -> bool {
        use self::Event::*;
        matches!(
            self,
            CognitionTurnFailed | CognitionTurnCancelled | CognitionTurnCompleted
        )
    }
}

type Request = [u64; 5];
type Origin = [u64; 4];
type Header = (Event, [Option<u64>; 5]);

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Flight {
        wake: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<[u64; 2]>,
    },
    Continuation {
        target: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        id: Option<u64>,
        current: bool,
    },
    Current {
        expected: [u64; 4],
        #[serde(deserialize_with = "Option::deserialize")]
        actual: Option<[Option<u64>; 4]>,
    },
    Lineage {
        expected: [u64; 7],
        actual: [u64; 7],
    },
    Terminal {
        request: Request,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Header>,
    },
    Start {
        request: Request,
        origin: Origin,
        logical_tick: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Header>,
    },
    Existing {
        origin: Origin,
        actual: [Option<u64>; 4],
    },
    Started {
        request: Request,
        origin: Origin,
        logical_tick: u64,
        context_digest: u64,
    },
    HandoffFailure {
        before: u64,
        after: u64,
    },
    Replan {
        expected: [u64; 2],
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<(Event, [Option<u64>; 2])>,
    },
    OldWake {
        present: bool,
    },
    OldId {
        #[serde(deserialize_with = "Option::deserialize")]
        id: Option<u64>,
    },
    Old {
        target: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        id: Option<u64>,
    },
    Next {
        expected: [u64; 7],
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<[u64; 7]>,
    },
    Captured {
        expected: [u64; 6],
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<(Event, [Option<u64>; 6])>,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    NextFlight,
    ReadContinuations {
        id: u64,
    },
    NextContinuation,
    ContinuationMissing,
    ValidateCurrentThenReadRegistry,
    CognitionContextMissing,
    CognitionContextMismatch,
    ValidateResume,
    CognitionResumeLineageMismatch,
    ScanTerminals,
    NextTerminal,
    CognitionTurnTerminal,
    ScanStarts,
    NextStart,
    ReadOrigin,
    CognitionResumeIdentityConflict,
    Handoff,
    AppendStart {
        event_kind: &'static str,
        request: Request,
        origin: Origin,
        logical_tick: u64,
        status: &'static str,
    },
    AppendContext {
        event_kind: &'static str,
        request: Request,
        origin: Origin,
        logical_tick: u64,
        status: &'static str,
        context_digest: u64,
    },
    PersistThenPublishAndReturnError,
    ReturnError,
    ScanReplans,
    PreviousReplan,
    ReadOldWake,
    DecodeWakeThenContinuations,
    ScanOld {
        id: u64,
    },
    NextOld,
    ScanNext,
    NextProposal,
    ScanContexts,
    NextContext,
    Replay,
    WakeNotInFlight,
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Event::*;
    use self::Input as I;
    match input {
        I::Flight { wake, row } => match row {
            None => ScanReplans,
            Some([key, id]) if key == wake => ReadContinuations { id },
            Some(_) => NextFlight,
        },
        I::Continuation {
            target,
            id,
            current,
        } => match id {
            None => ContinuationMissing,
            Some(key) if key != target => NextContinuation,
            Some(_) if current => ValidateCurrentThenReadRegistry,
            Some(_) => ValidateResume,
        },
        I::Current { expected, actual } => match actual {
            None => CognitionContextMissing,
            Some(fields) if fields == expected.map(Some) => ValidateResume,
            Some(_) => CognitionContextMismatch,
        },
        I::Lineage { expected, actual } => {
            if expected == actual {
                ScanTerminals
            } else {
                CognitionResumeLineageMismatch
            }
        }
        I::Terminal { request, row } => match row {
            None => ScanStarts,
            Some((kind, fields)) => {
                if fields == request.map(Some) && kind.terminal() {
                    CognitionTurnTerminal
                } else {
                    NextTerminal
                }
            }
        },
        I::Start {
            request,
            origin,
            logical_tick,
            row,
        } => match row {
            Some((TurnStarted, fields)) if fields == request.map(Some) => ReadOrigin,
            Some(_) => NextStart,
            None => AppendStart {
                event_kind: "TurnStarted",
                request,
                origin,
                logical_tick,
                status: "running",
            },
        },
        I::Existing { origin, actual } => {
            if actual == origin.map(Some) {
                Handoff
            } else {
                CognitionResumeIdentityConflict
            }
        }
        I::Started {
            request,
            origin,
            logical_tick,
            context_digest,
        } => AppendContext {
            event_kind: "ContextCaptured",
            request,
            origin,
            logical_tick,
            status: "running",
            context_digest,
        },
        I::HandoffFailure { before, after } => {
            if before == after {
                ReturnError
            } else {
                PersistThenPublishAndReturnError
            }
        }
        I::Replan { expected, row } => match row {
            None => WakeNotInFlight,
            Some((ContinuationReplanned, pair)) if pair == expected.map(Some) => ReadOldWake,
            Some(_) => PreviousReplan,
        },
        I::OldWake { present: true } => DecodeWakeThenContinuations,
        I::OldWake { present: false } => WakeNotInFlight,
        I::OldId { id: Some(id) } => ScanOld { id },
        I::OldId { id: None } => WakeNotInFlight,
        I::Old { target, id } => match id {
            None => WakeNotInFlight,
            Some(key) if key == target => ScanNext,
            Some(_) => NextOld,
        },
        I::Next { expected, row } => match row {
            None => WakeNotInFlight,
            Some(fields) if fields == expected => ScanContexts,
            Some(_) => NextProposal,
        },
        I::Captured { expected, row } => match row {
            None => WakeNotInFlight,
            Some((ContextCaptured, fields)) if fields == expected.map(Some) => Replay,
            Some(_) => NextContext,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::Event::*;
    use super::{Decision, Input as I, decide};
    use serde_json::{Value, json};

    const REQUEST: [u64; 5] = [1, 2, 3, 4, 5];
    const ORIGIN: [u64; 4] = [6, 7, 8, 9];

    fn run(value: Value) -> Decision {
        let bytes = serde_cbor::to_vec(&value).unwrap();
        decide(serde_cbor::from_slice(&bytes).unwrap())
    }

    #[test]
    fn only_exhausted_flights_enter_replay() {
        let scan = |row| decide(I::Flight { wake: 9, row });
        assert_eq!(scan(Some([0, 8])), NextFlight);
        assert_eq!(scan(Some([9, 8])), ReadContinuations { id: 8 });
        assert_eq!(scan(None), ScanReplans);
        let lookup = |id, current| {
            decide(I::Continuation {
                target: 8,
                id,
                current,
            })
        };
        assert_eq!(lookup(None, true), ContinuationMissing);
        assert_eq!(lookup(Some(9), true), NextContinuation);
        assert_eq!(lookup(Some(8), true), ValidateCurrentThenReadRegistry);
        assert_eq!(lookup(Some(8), false), ValidateResume);
    }

    #[test]
    fn missing_registry_is_not_a_null_entry() {
        let expected = [1, 2, 3, 4];
        let check = |actual| decide(I::Current { expected, actual });
        assert_eq!(check(None), CognitionContextMissing);
        assert_eq!(check(Some([None; 4])), CognitionContextMismatch);
        assert_eq!(check(Some(expected.map(Some))), ValidateResume);
    }

    #[test]
    fn every_link_in_the_lineage_is_required() {
        let expected = [9, 1, 6, 7, 2, 3, 4];
        let check = |actual| decide(I::Lineage { expected, actual });
        assert_eq!(check(expected), ScanTerminals);
        for i in 0..7 {
            let mut actual = expected;
            actual[i] = 0;
            assert_eq!(check(actual), CognitionResumeLineageMismatch);
        }
    }

    #[test]
    fn a_later_terminal_beats_an_earlier_start() {
        let request = REQUEST;
        let check = |row| decide(I::Terminal { request, row });
        let fields = request.map(Some);
        assert_eq!(check(Some((TurnStarted, fields))), NextTerminal);
        let endings = [
            CognitionTurnFailed,
            CognitionTurnCancelled,
            CognitionTurnCompleted,
        ];
        for event in endings {
            let mut other = fields;
            other[4] = None;
            assert_eq!(check(Some((event, other))), NextTerminal);
            assert_eq!(check(Some((event, fields))), CognitionTurnTerminal);
        }
        assert_eq!(check(None), ScanStarts);
    }

    #[test]
    fn first_matching_start_checks_origin_once() {
        let origin = ORIGIN;
        let check = |row| {
            decide(I::Start {
                request: REQUEST,
                origin,
                logical_tick: 9,
                row,
            })
        };
        assert_eq!(check(Some((TurnStarted, [None; 5]))), NextStart);
        let row = Some((TurnStarted, REQUEST.map(Some)));
        assert_eq!(check(row), ReadOrigin);
        let existing = |actual| decide(I::Existing { origin, actual });
        let mut actual = origin.map(Some);
        assert_eq!(existing(actual), Handoff);
        actual[2] = None;
        assert_eq!(existing(actual), CognitionResumeIdentityConflict);
    }

    #[test]
    fn capture_follows_successful_start_append() {
        let first = run(json!({
            "kind":"start","request":REQUEST,"origin":ORIGIN,"logical_tick":9,"row":null
        }));
        let start = serde_json::to_value(first).unwrap();
        assert_eq!(start["event_kind"], "TurnStarted");
        assert!(start.get("context_digest").is_none());
        let second = run(json!({
            "kind":"started","request":start["request"],"origin":start["origin"],
            "logical_tick":start["logical_tick"],"context_digest":10
        }));
        let expected = json!({
            "kind":"append_context","event_kind":"ContextCaptured","request":REQUEST,
            "origin":ORIGIN,"logical_tick":9,"status":"running","context_digest":10
        });
        assert_eq!(serde_json::to_value(second).unwrap(), expected);
    }

    #[test]
    fn preserve_nested_cleanup_on_handoff_failure() {
        let error = |after| decide(I::HandoffFailure { before: 3, after });
        assert_eq!(error(3), ReturnError);
        assert_eq!(error(4), PersistThenPublishAndReturnError);
    }

    #[test]
    fn latest_replan_for_wake_and_agent_is_final() {
        let expected = [9, 1];
        let check = |row| decide(I::Replan { expected, row });
        let pair = expected.map(Some);
        assert_eq!(check(Some((Other, pair))), PreviousReplan);
        let wrong = (ContinuationReplanned, [Some(9), Some(2)]);
        assert_eq!(check(Some(wrong)), PreviousReplan);
        assert_eq!(check(Some((ContinuationReplanned, pair))), ReadOldWake);
        let wake = |present| decide(I::OldWake { present });
        assert_eq!(wake(false), WakeNotInFlight);
        assert_eq!(wake(true), DecodeWakeThenContinuations);
        assert_eq!(decide(I::OldId { id: None }), WakeNotInFlight);
    }

    #[test]
    fn restart_for_the_full_proposal_identity() {
        let old = |id| decide(I::Old { target: 8, id });
        assert_eq!(old(None), WakeNotInFlight);
        assert_eq!(old(Some(7)), NextOld);
        assert_eq!(old(Some(8)), ScanNext);
        let expected = [1, 2, 3, 4, 11, 6, 7];
        let check = |row| decide(I::Next { expected, row });
        for i in 0..7 {
            let mut row = expected;
            row[i] = 0;
            assert_eq!(check(Some(row)), NextProposal);
        }
        assert_eq!(check(None), WakeNotInFlight);
        assert_eq!(check(Some(expected)), ScanContexts);
    }

    #[test]
    fn replay_requires_both_request_and_context_digests() {
        let expected = [1, 2, 3, 4, 5, 10];
        let check = |row| decide(I::Captured { expected, row });
        let mut fields = expected.map(Some);
        assert_eq!(check(Some((TurnStarted, fields))), NextContext);
        assert_eq!(check(Some((ContextCaptured, fields))), Replay);
        for i in 0..6 {
            fields = expected.map(Some);
            fields[i] = None;
            assert_eq!(check(Some((ContextCaptured, fields))), NextContext);
        }
        assert_eq!(check(None), WakeNotInFlight);
    }

    #[test]
    fn explicit_end_and_exact_event_kinds() {
        let mut action = json!({"kind":"terminal","request":REQUEST});
        assert!(serde_json::from_value::<I>(action.clone()).is_err());
        action["row"] = json!(["CognitionTurnFailed", REQUEST]);
        assert_eq!(run(action.clone()), CognitionTurnTerminal);
        action["extra"] = json!(true);
        assert!(serde_json::from_value::<I>(action).is_err());
    }
}
