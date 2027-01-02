//! Private dispatch policy. Bind every step to the same paid request,
//! journal snapshot, cursor and previous result. Keep real credentials,
//! agent lookup, context authentication, full digests, durable publication
//! and provider I/O on the host. An interrupted read or call aborts.
//!
//! Start after the native identity checks. Reuse the Turn scan from
//! agent.continuation_admission (native journal "kind", either digest).
//! Send its final result to Registration. Check the original invocation
//! key by UTF-8 byte length and trimmed emptiness, without normalizing it.
//!
//! Freeze the journal as in events_for. Restart at its beginning for each
//! pass, retaining original order. Use "event_kind" here. Intern exact
//! strings injectively, including the invocation key. Request identity is
//! [agent, session, turn, decision request, request digest]. Do not match
//! origin digests during these scans. Use null for a missing or mistyped
//! field, Other for unknown event names and a null row only at exhaustion.
//!
//! Only ReadAttempt reads the historical key, retry and transport attempt.
//! Use the same key and retry throughout and initialize highest to zero.
//! Append uses the original request fields and current tick. Replay emits
//! no event. A successful decision alone never authorizes a provider call.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Registration {
    TurnRegistered,
    ContinuationTurnUnregistered,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pass {
    Terminal,
    Context,
    Dispatch,
}

#[derive(Deserialize)]
pub enum Event {
    CognitionTurnFailed,
    CognitionTurnCancelled,
    CognitionTurnCompleted,
    ContextCaptured,
    RequestDispatched,
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    event_kind: Event,
    request: [Option<u64>; 5],
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Registration {
        result: Registration,
    },
    Validate {
        bytes: u64,
        blank: bool,
        retry: u64,
        attempt: u64,
    },
    Scan {
        pass: Pass,
        request: [u64; 5],
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Row>,
    },
    Attempt {
        key: u64,
        retry: u64,
        highest: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        prior_key: Option<u64>,
        #[serde(deserialize_with = "Option::deserialize")]
        prior_retry: Option<u64>,
        #[serde(deserialize_with = "Option::deserialize")]
        prior_attempt: Option<u64>,
    },
    Finish {
        key: u64,
        retry: u64,
        attempt: u64,
        highest: u64,
        tick: u64,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    CognitionTurnUnregistered,
    ReadInvocation,
    CognitionDispatchInvalid,
    ScanTerminals,
    CognitionTurnTerminal,
    ScanContexts,
    CognitionContextMissing,
    ScanDispatches,
    Next,
    ReadAttempt,
    Continue {
        highest: u64,
    },
    Finish,
    CognitionDispatchConflict,
    Replay,
    Append {
        event_kind: &'static str,
        provider_invocation_key: u64,
        retry_seq: u64,
        transport_attempt: u64,
        logical_tick: u64,
        status: &'static str,
    },
}

fn scan(pass: Pass, request: [u64; 5], row: Option<Row>) -> Decision {
    use self::Decision::*;
    use self::Event::*;
    let Some(row) = row else {
        return match pass {
            Pass::Terminal => ScanContexts,
            Pass::Context => CognitionContextMissing,
            Pass::Dispatch => Finish,
        };
    };
    if row.request != request.map(Some) {
        return Next;
    }
    match (pass, row.event_kind) {
        (Pass::Terminal, CognitionTurnFailed | CognitionTurnCancelled | CognitionTurnCompleted) => {
            CognitionTurnTerminal
        }
        (Pass::Context, ContextCaptured) => ScanDispatches,
        (Pass::Dispatch, RequestDispatched) => ReadAttempt,
        _ => Next,
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Registration { result } => match result {
            Registration::TurnRegistered => ReadInvocation,
            Registration::ContinuationTurnUnregistered => CognitionTurnUnregistered,
        },
        I::Validate {
            bytes,
            blank,
            retry,
            attempt,
        } => {
            if blank || bytes == 0 || bytes > 256 || retry == 0 || attempt == 0 {
                CognitionDispatchInvalid
            } else {
                ScanTerminals
            }
        }
        I::Scan { pass, request, row } => scan(pass, request, row),
        I::Attempt {
            key,
            retry,
            highest,
            prior_key,
            prior_retry,
            prior_attempt,
        } => {
            if prior_key != Some(key) || prior_retry != Some(retry) {
                return CognitionDispatchConflict;
            }
            Continue {
                highest: highest.max(prior_attempt.unwrap_or_default()),
            }
        }
        I::Finish {
            key,
            retry,
            attempt,
            highest,
            tick,
        } => {
            if retry == 0 || attempt == 0 {
                return CognitionDispatchInvalid;
            }
            // A positive maximum came from a real matching dispatch. An
            // older exact attempt is stale even if seen earlier in the scan.
            if attempt == highest {
                Replay
            } else if highest.checked_add(1) == Some(attempt) {
                Append {
                    event_kind: "RequestDispatched",
                    provider_invocation_key: key,
                    retry_seq: retry,
                    transport_attempt: attempt,
                    logical_tick: tick,
                    status: "waiting_provider",
                }
            } else {
                CognitionDispatchConflict
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::Input as I;
    use super::*;
    use serde_json::{Value, json};

    fn run(action: Value) -> Decision {
        let bytes = serde_cbor::to_vec(&action).unwrap();
        decide(serde_cbor::from_slice(&bytes).unwrap())
    }

    #[test]
    fn registration_must_finish_before_dispatch() {
        let check = |kind: &str| run(json!({"kind":"registration","result":{"kind":kind}}));
        assert_eq!(check("turn_registered"), ReadInvocation);
        assert_eq!(
            check("continuation_turn_unregistered"),
            CognitionTurnUnregistered
        );
        let pending = json!({"kind":"registration","result":{"kind":"read_turn"}});
        assert!(serde_json::from_value::<I>(pending).is_err());
    }

    #[test]
    fn validate_original_key_length_and_counters() {
        let check = |bytes, blank, retry, attempt| {
            decide(I::Validate {
                bytes,
                blank,
                retry,
                attempt,
            })
        };
        assert_eq!(check(256, false, 1, 1), ScanTerminals);
        assert_eq!(check(257, false, 1, 1), CognitionDispatchInvalid);
        assert_eq!(check(2, true, 1, 1), CognitionDispatchInvalid);
        assert_eq!(check(1, false, 0, 1), CognitionDispatchInvalid);
        assert_eq!(check(1, false, 1, 0), CognitionDispatchInvalid);
    }

    fn probe(pass: &str, event: &str, key: Value) -> Decision {
        run(json!({
            "kind":"scan","pass":pass,"request":[1,2,3,4,5],
            "row":{"event_kind":event,"request":key}
        }))
    }

    #[test]
    fn a_terminal_event_wins_even_after_a_matching_context() {
        for name in [
            "CognitionTurnFailed",
            "CognitionTurnCancelled",
            "CognitionTurnCompleted",
        ] {
            let key = json!([1, 2, 3, 4, 5]);
            assert_eq!(probe("terminal", "ContextCaptured", key.clone()), Next);
            assert_eq!(probe("terminal", name, key), CognitionTurnTerminal);
        }
    }

    #[test]
    fn identity_requires_every_original_field() {
        for i in 0..5 {
            let mut key = json!([1, 2, 3, 4, 5]);
            key[i] = Value::Null;
            assert_eq!(probe("context", "ContextCaptured", key.clone()), Next);
            key[i] = json!(0);
            assert_eq!(probe("dispatch", "RequestDispatched", key), Next);
        }
    }

    #[test]
    fn exhausted_scans_have_distinct_outcomes() {
        let end = |pass| scan(pass, [1; 5], None);
        assert_eq!(end(Pass::Terminal), ScanContexts);
        assert_eq!(end(Pass::Context), CognitionContextMissing);
        assert_eq!(end(Pass::Dispatch), Finish);
        let missing = json!({"kind":"scan","pass":"terminal","request":[1,2,3,4,5]});
        assert!(serde_json::from_value::<I>(missing).is_err());
    }

    #[test]
    fn context_and_dispatch_use_separate_passes() {
        let key = json!([1, 2, 3, 4, 5]);
        assert_eq!(probe("context", "Unrelated", key.clone()), Next);
        assert_eq!(
            probe("context", "ContextCaptured", key.clone()),
            ScanDispatches
        );
        assert_eq!(probe("dispatch", "RequestDispatched", key), ReadAttempt);
    }

    fn fold(key: Option<u64>, retry: Option<u64>, attempt: Option<u64>) -> Decision {
        decide(I::Attempt {
            key: 7,
            retry: 1,
            highest: 3,
            prior_key: key,
            prior_retry: retry,
            prior_attempt: attempt,
        })
    }

    #[test]
    fn incompatible_history_overrides_a_previous_exact_attempt() {
        assert_eq!(fold(Some(8), Some(1), Some(3)), CognitionDispatchConflict);
        assert_eq!(fold(None, Some(1), Some(3)), CognitionDispatchConflict);
        assert_eq!(fold(Some(7), None, Some(3)), CognitionDispatchConflict);
        assert_eq!(fold(Some(7), Some(2), Some(3)), CognitionDispatchConflict);
    }

    #[test]
    fn missing_attempt_defaults_to_zero_and_maximum_never_drops() {
        let highest = Continue { highest: 3 };
        assert_eq!(fold(Some(7), Some(1), None), highest);
        assert_eq!(fold(Some(7), Some(1), Some(2)), highest);
        assert_eq!(fold(Some(7), Some(1), Some(9)), Continue { highest: 9 });
    }

    fn finish(highest: u64, attempt: u64) -> Decision {
        decide(I::Finish {
            key: 7,
            retry: 1,
            highest,
            attempt,
            tick: 9,
        })
    }

    #[test]
    fn identical_latest_replays_but_gaps_and_stale_retries_do_not() {
        assert_eq!(finish(0, 2), CognitionDispatchConflict);
        assert_eq!(finish(2, 1), CognitionDispatchConflict);
        assert_eq!(finish(2, 2), Replay);
        assert_eq!(finish(u64::MAX, u64::MAX), Replay);
        assert_eq!(finish(u64::MAX, 1), CognitionDispatchConflict);
    }

    #[test]
    fn append_keeps_the_original_key_and_tick() {
        assert_eq!(
            finish(2, 3),
            Append {
                event_kind: "RequestDispatched",
                provider_invocation_key: 7,
                retry_seq: 1,
                transport_attempt: 3,
                logical_tick: 9,
                status: "waiting_provider",
            }
        );
    }
}
