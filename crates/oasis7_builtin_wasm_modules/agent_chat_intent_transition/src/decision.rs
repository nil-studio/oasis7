//! Private chat steps, bound to one paid request, snapshot and prior decisions.
//! Host keeps authentication, authority normalization, nonce, ID and digest
//! derivation, proofs, summaries, journal validation and publication. Failed
//! reads abort. Null means confirmed absence. Intern exact bytes injectively,
//! reserving zero for the empty string. Never send messages or credentials.
//!
//! Service alone checks raw replacement after nonce, then durable disposition
//! before recording (a hit rejects fresh admission). Recorder starts at Header
//! with normalized inputs. Count trimmed Unicode scalars, then send only control
//! codes in order until null. Resolve accepted summary before agent lookup.
//! Derive both IDs, probe ledger then retained history. Expected kind/source
//! handles are for agent_chat/player. Replay returns the original event sequence.
//!
//! Only a durable miss reads current. Same key uses Legacy, ignoring effect
//! binding, logical_time and updated_at but comparing intent_tick exactly.
//! CheckParticipant runs check_unversioned_agent before
//! Replace on that same head. Supersede first, preserving metadata and setting
//! replaced_by. Append plans are provisional. Validate each event against the
//! authoritative reducer and verify its sequence. Replays never emit.
//!
//! Provider uses the trimmed triple and live ledger only. ReplayFailure returns
//! the stored disposition. Transition updates the current row, summary, tick,
//! sequence and reasons. Verify append and reread the durable disposition.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Proposed,
    Submitted,
    Accepted,
    Blocked,
    Completed,
    Rejected,
    Expired,
    Cancelled,
    Superseded,
    Other,
}

impl Status {
    // Match raw status literals exactly. All other strings map to Other.
    fn terminal(self) -> bool {
        use self::Status::*;
        let closed = [Completed, Rejected, Expired, Cancelled, Superseded];
        closed.contains(&self)
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    Blocked,
    Rejected,
}

impl Failure {
    fn status(self) -> Status {
        match self {
            Self::Blocked => Status::Blocked,
            Self::Rejected => Status::Rejected,
        }
    }
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    actor: u64,
    digest: u64,
    agent: u64,
    kind: u64,
    source: u64,
    // intent_tick, world handle, reorg_epoch and authority_scope handle.
    authority: (Option<u64>, Option<u64>, Option<u64>, Option<u64>),
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    identity: Identity,
    event_seq: u64,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Payload {
    record: Record,
    version: u32,
    summary: u64,
    status: Status,
    // Presence of target, receipt, reason code, reason summary and replaced_by.
    present: [bool; 5],
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Head {
    id: u64,
    status: Status,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FailureRow {
    agent: u64,
    digest: u64,
    status: Status,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Service {
        #[serde(deserialize_with = "Option::deserialize")]
        current: Option<Head>,
        #[serde(deserialize_with = "Option::deserialize")]
        replaces: Option<u64>,
    },
    Header {
        player: u64,
        agent: u64,
        sequence: u64,
    },
    Length {
        characters: u64,
    },
    Control {
        #[serde(deserialize_with = "Option::deserialize")]
        code: Option<u32>,
    },
    Agent {
        exists: bool,
    },
    Durable {
        expected: Identity,
        #[serde(deserialize_with = "Option::deserialize")]
        recorded: Option<Record>,
    },
    Current {
        intent: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        current: Option<u64>,
    },
    Legacy {
        expected: Identity,
        accepted_summary: u64,
        payload: Payload,
    },
    Replace {
        #[serde(deserialize_with = "Option::deserialize")]
        current: Option<Head>,
        #[serde(deserialize_with = "Option::deserialize")]
        replaces: Option<u64>,
    },
    Provider {
        agent: u64,
        intent: u64,
        digest: u64,
    },
    FailureLedger {
        agent: u64,
        digest: u64,
        failure: Failure,
        #[serde(deserialize_with = "Option::deserialize")]
        recorded: Option<FailureRow>,
    },
    FailureCurrent {
        intent: u64,
        failure: Failure,
        #[serde(deserialize_with = "Option::deserialize")]
        current: Option<u64>,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    ServiceReplacementMismatch,
    CheckDisposition,
    EmptyPlayer,
    EmptyAgent,
    ZeroSequence,
    CountCharacters,
    EmptySummary,
    SummaryTooLong,
    NextControl,
    ForbiddenControl,
    InvalidContinuation,
    ResolveSummaryThenAgent,
    AgentNotFound,
    ReadDurable,
    DurableConflict,
    Replay {
        event_seq: u64,
    },
    ReadCurrent,
    CheckLegacyPayload,
    PayloadConflict,
    CheckParticipant,
    ExplicitReplacementRequired,
    BeforeAcceptance,
    TerminalTarget,
    MissingTarget,
    Append {
        supersede: Option<u64>,
        stages: [Status; 3],
    },
    InvalidFailureIdentity,
    ReadFailureLedger,
    FailureNotRecorded,
    FailureIdentityConflict,
    ReplayFailure,
    FailureNotAccepted,
    ReadFailureCurrent,
    MissingCurrent,
    DifferentCurrent,
    Transition {
        status: Status,
        reason_code: &'static str,
        reason_summary: &'static str,
    },
}

fn replace(current: Option<Head>, replaces: Option<u64>) -> Decision {
    use self::Decision::*;
    use self::Status::*;
    let supersede = match current {
        None if replaces.is_some() => return MissingTarget,
        None => None,
        Some(h) if h.status.terminal() && replaces.is_some() => return TerminalTarget,
        Some(h) if h.status.terminal() => None,
        Some(h) if replaces != Some(h.id) => return ExplicitReplacementRequired,
        Some(h) if matches!(h.status, Proposed | Submitted) => return BeforeAcceptance,
        Some(h) => Some(h.id),
    };
    Append {
        supersede,
        stages: [Proposed, Submitted, Accepted],
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Service { current, replaces } => {
            if replaces == current.filter(|h| !h.status.terminal()).map(|h| h.id) {
                CheckDisposition
            } else {
                ServiceReplacementMismatch
            }
        }
        I::Header { player: 0, .. } => EmptyPlayer,
        I::Header { agent: 0, .. } => EmptyAgent,
        I::Header { sequence: 0, .. } => ZeroSequence,
        I::Header { .. } => CountCharacters,
        I::Length { characters: 0 } => EmptySummary,
        I::Length { characters } if characters > 512 => SummaryTooLong,
        I::Length { .. } => NextControl,
        I::Control { code } => match code {
            None => ResolveSummaryThenAgent,
            Some(9 | 10 | 13) => NextControl,
            Some(0..=8 | 11..=12 | 14..=31 | 127..=159) => ForbiddenControl,
            Some(_) => InvalidContinuation,
        },
        I::Agent { exists: false } => AgentNotFound,
        I::Agent { exists: true } => ReadDurable,
        I::Durable { expected, recorded } => match recorded {
            None => ReadCurrent,
            Some(r) if r.identity == expected => Replay {
                event_seq: r.event_seq,
            },
            Some(_) => DurableConflict,
        },
        I::Current { intent, current } if current == Some(intent) => CheckLegacyPayload,
        I::Current { .. } => CheckParticipant,
        I::Legacy {
            expected,
            accepted_summary,
            payload: p,
        } => {
            let id = p.record.identity;
            let compatible = Identity {
                actor: expected.actor,
                digest: expected.digest,
                ..id
            };
            if p.version != 2
                || compatible != expected
                || p.summary != accepted_summary
                || p.status != Status::Accepted
                || p.present.contains(&true)
                || (id.actor != 0 && id.actor != expected.actor)
                || (id.digest != 0 && id.digest != expected.digest)
            {
                PayloadConflict
            } else {
                Replay {
                    event_seq: p.record.event_seq,
                }
            }
        }
        I::Replace { current, replaces } => replace(current, replaces),
        I::Provider { agent: 0, .. }
        | I::Provider { intent: 0, .. }
        | I::Provider { digest: 0, .. } => InvalidFailureIdentity,
        I::Provider { .. } => ReadFailureLedger,
        I::FailureLedger {
            agent,
            digest,
            failure,
            recorded,
        } => match recorded {
            None => FailureNotRecorded,
            Some(r) if r.agent != agent || r.digest != digest => FailureIdentityConflict,
            Some(r) if r.status == failure.status() => ReplayFailure,
            Some(r) if r.status != Status::Accepted => FailureNotAccepted,
            Some(_) => ReadFailureCurrent,
        },
        I::FailureCurrent {
            intent,
            failure,
            current,
        } => match current {
            None => MissingCurrent,
            Some(id) if id != intent => DifferentCurrent,
            Some(_) => {
                let (reason_code, reason_summary) = match failure {
                    Failure::Blocked => (
                        "provider_unavailable",
                        "Agent service is temporarily unavailable",
                    ),
                    Failure::Rejected => (
                        "provider_rejected",
                        "Agent service rejected this instruction",
                    ),
                };
                Transition {
                    status: failure.status(),
                    reason_code,
                    reason_summary,
                }
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::Input as I;
    use super::Status::*;
    use super::*;
    use serde_json::json;

    fn identity() -> Identity {
        Identity {
            actor: 1,
            agent: 2,
            digest: 3,
            kind: 4,
            source: 5,
            authority: (Some(6), Some(7), Some(0), Some(8)),
        }
    }

    #[test]
    fn scalar_count_precedes_control_scan() {
        let len = |characters| decide(I::Length { characters });
        assert_eq!(len(0), EmptySummary);
        assert_eq!(len(512), NextControl);
        assert_eq!(len(513), SummaryTooLong);
        let check = |code| decide(I::Control { code });
        assert_eq!(check(Some(9)), NextControl);
        assert_eq!(check(Some(159)), ForbiddenControl);
        assert_eq!(check(None), ResolveSummaryThenAgent);
    }

    #[test]
    fn durable_retry_requires_exact_actor_and_authority() {
        let expected = identity();
        let read = |recorded| decide(I::Durable { expected, recorded });
        let mut old = Record {
            identity: expected,
            event_seq: 9,
        };
        assert_eq!(read(None), ReadCurrent);
        assert_eq!(read(Some(old)), Replay { event_seq: 9 });
        old.identity.actor = 0;
        assert_eq!(read(Some(old)), DurableConflict);
        old.identity = expected;
        old.identity.authority.2 = None;
        assert_eq!(read(Some(old)), DurableConflict);
    }

    #[test]
    fn current_payload_allows_only_empty_legacy_identifiers() {
        let expected = identity();
        let lookup = |payload| {
            decide(I::Legacy {
                expected,
                accepted_summary: 7,
                payload,
            })
        };
        let mut identity = expected;
        identity.actor = 0;
        identity.digest = 0;
        let mut p = Payload {
            record: Record {
                identity,
                event_seq: 8,
            },
            version: 2,
            summary: 7,
            status: Accepted,
            present: [false; 5],
        };
        assert_eq!(lookup(p), Replay { event_seq: 8 });
        p.present[1] = true;
        assert_eq!(lookup(p), PayloadConflict);
        p.present[1] = false;
        p.record.identity.digest = 11;
        assert_eq!(lookup(p), PayloadConflict);
    }

    fn head(status: Status) -> Option<Head> {
        Some(Head { id: 9, status })
    }

    #[test]
    fn service_has_an_earlier_raw_replacement_check() {
        let current = head(Submitted);
        let check = |replaces| decide(I::Service { current, replaces });
        assert_eq!(check(None), ServiceReplacementMismatch);
        assert_eq!(check(Some(9)), CheckDisposition);
        let intent = 9;
        let key = |current| decide(I::Current { intent, current });
        assert_eq!(key(Some(9)), CheckLegacyPayload);
        assert_eq!(key(Some(8)), CheckParticipant);
    }

    #[test]
    fn bad_replacement_wins_over_premature_supersession() {
        for s in [Proposed, Submitted] {
            assert_eq!(replace(head(s), Some(8)), ExplicitReplacementRequired);
            assert_eq!(replace(head(s), Some(9)), BeforeAcceptance);
        }
    }

    #[test]
    fn terminal_or_missing_target_cannot_be_named() {
        let direct = Append {
            supersede: None,
            stages: [Proposed, Submitted, Accepted],
        };
        assert_eq!(replace(None, Some(9)), MissingTarget);
        assert_eq!(replace(None, None), direct);
        for s in [Completed, Rejected, Expired, Cancelled, Superseded] {
            assert_eq!(replace(head(s), None), direct);
            assert_eq!(replace(head(s), Some(9)), TerminalTarget);
        }
    }

    #[test]
    fn blocked_is_active_and_requires_supersession() {
        let input = json!({
            "kind":"replace","current":{"id":9,"status":"blocked"},"replaces":9
        });
        let bytes = serde_cbor::to_vec(&input).unwrap();
        let result = decide(serde_cbor::from_slice(&bytes).unwrap());
        let expected = json!({
            "kind":"append","supersede":9,"stages":["proposed","submitted","accepted"]
        });
        assert_eq!(serde_json::to_value(result).unwrap(), expected);
        assert_eq!(replace(head(Blocked), None), ExplicitReplacementRequired);
        let bad = json!({"kind":"replace","current":null});
        assert!(serde_json::from_value::<I>(bad).is_err());
    }

    #[test]
    fn failure_replays_after_identity_before_current_lookup() {
        let run = |recorded| {
            decide(I::FailureLedger {
                agent: 2,
                digest: 3,
                failure: Failure::Blocked,
                recorded,
            })
        };
        let prior = |digest, status| {
            run(Some(FailureRow {
                agent: 2,
                digest,
                status,
            }))
        };
        assert_eq!(run(None), FailureNotRecorded);
        assert_eq!(prior(4, Blocked), FailureIdentityConflict);
        assert_eq!(prior(3, Blocked), ReplayFailure);
        assert_eq!(prior(3, Rejected), FailureNotAccepted);
        assert_eq!(prior(3, Accepted), ReadFailureCurrent);
    }

    #[test]
    fn provider_failure_requires_the_exact_current_intent() {
        let run = |current| {
            decide(I::FailureCurrent {
                intent: 8,
                failure: Failure::Rejected,
                current,
            })
        };
        assert_eq!(run(None), MissingCurrent);
        assert_eq!(run(Some(9)), DifferentCurrent);
        let Transition { status, .. } = run(Some(8)) else {
            panic!()
        };
        assert_eq!(status, Rejected);
    }
}
