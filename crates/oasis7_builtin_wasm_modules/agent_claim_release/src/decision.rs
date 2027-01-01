//! ReleaseAgentClaim admission and validation of recorded release dates.
//! No acquisition, upkeep, terminal release or bond accounting.
//!
//! Bind all inputs to one command and snapshot. Key is an injective class
//! of exact UTF-8 bytes across these IDs. Do not trim, canonicalize or hash.
//! The host retains original text, diagnostics, authorization and writes.
//!
//! Live: verify inline auth and nonce before Actor. On ReadClaim fetch
//! ONLY the target claim (Paged: accepted row, then tombstone, then base).
//! Charge the original two visits and claimer + owner bytes for a found
//! Paged row. Lookup, metering and cancellation failures are not absence.
//! Use the governance epoch at the action, never a tick or an epoch quote.
//! A successful Request still requires the host's signed owner-account
//! check, including its original starter fallback, before event creation.
//!
//! Recorded: enter only after the original actor and claim reads and the
//! recorded account and nonce checks. Keep the event's dates. Both paths
//! read at the event target but apply the date pair at the row's target.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Claim {
    target: Key,
    owner: Key,
    #[serde(deserialize_with = "Option::deserialize")]
    release_requested_at_epoch: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Live {
    claim: Claim,
    release_cooldown_epochs: u64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Actor {
        claimer: Key,
        target: Key,
        exists: bool,
    },
    Request {
        claimer: Key,
        target: Key,
        epoch: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Live>,
    },
    Recorded {
        claimer: Key,
        target: Key,
        claim: Claim,
        requested_at_epoch: u64,
        ready_at_epoch: u64,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    AgentNotFound {
        claimer: Key,
    },
    ReadClaim {
        target: Key,
    },
    RuleMissing {
        target: Key,
    },
    RuleOwnerMismatch {
        target: Key,
        owner: Key,
        claimer: Key,
    },
    RecordedOwnerMismatch {
        target: Key,
        owner: Key,
        claimer: Key,
    },
    // Live maps this through ReleaseDenial::Replay, not ReleaseRule.
    // Recorded preparation reports ResourceBalanceInvalid directly.
    AlreadyRequested {
        target: Key,
    },
    EpochMismatch {
        target: Key,
        requested: u64,
        ready: u64,
    },
    PrepareRequest {
        claimer: Key,
        target: Key,
        write_key: Key,
        requested_at_epoch: u64,
        ready_at_epoch: u64,
    },
    ApplyRecorded {
        write_key: Key,
        requested_at_epoch: u64,
        ready_at_epoch: u64,
    },
}

#[derive(Clone, Copy)]
enum Dates {
    Live { epoch: u64, cooldown: u64 },
    Recorded { requested: u64, ready: u64 },
}

fn prepare(claimer: Key, target: Key, claim: Claim, dates: Dates) -> Decision {
    use self::Decision::*;

    let (requested_at_epoch, ready_at_epoch) = match dates {
        Dates::Live { epoch, cooldown } => (epoch, epoch.saturating_add(cooldown)),
        Dates::Recorded { requested, ready } => (requested, ready),
    };
    let owner = claim.owner;
    if owner != claimer {
        return match dates {
            Dates::Live { .. } => RuleOwnerMismatch { target, owner, claimer },
            Dates::Recorded { .. } => RecordedOwnerMismatch { target, owner, claimer },
        };
    }
    if claim.release_requested_at_epoch.is_some() {
        return AlreadyRequested { target };
    }
    if ready_at_epoch < requested_at_epoch {
        return EpochMismatch {
            target,
            requested: requested_at_epoch,
            ready: ready_at_epoch,
        };
    }
    match dates {
        Dates::Live { .. } => PrepareRequest {
            claimer,
            target,
            write_key: claim.target,
            requested_at_epoch,
            ready_at_epoch,
        },
        Dates::Recorded { .. } => ApplyRecorded {
            write_key: claim.target,
            requested_at_epoch,
            ready_at_epoch,
        },
    }
}

pub fn decide(input: Input) -> Decision {
    match input {
        Input::Actor {
            claimer,
            target,
            exists,
        } => {
            if exists {
                Decision::ReadClaim { target }
            } else {
                Decision::AgentNotFound { claimer }
            }
        }
        Input::Request {
            claimer,
            target,
            epoch,
            row,
        } => {
            let Some(row) = row else {
                return Decision::RuleMissing { target };
            };
            let dates = Dates::Live {
                epoch,
                cooldown: row.release_cooldown_epochs,
            };
            prepare(claimer, target, row.claim, dates)
        }
        Input::Recorded {
            claimer,
            target,
            claim,
            requested_at_epoch,
            ready_at_epoch,
        } => {
            let dates = Dates::Recorded {
                requested: requested_at_epoch,
                ready: ready_at_epoch,
            };
            prepare(claimer, target, claim, dates)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::{Claim, Decision, Input, Live, decide};

    fn claim(owner: u64, prior: Option<u64>) -> Claim {
        Claim {
            target: 8,
            owner,
            release_requested_at_epoch: prior,
        }
    }

    fn request(claim: Claim, epoch: u64, cooldown: u64) -> Decision {
        decide(Input::Request {
            claimer: 1,
            target: 8,
            epoch,
            row: Some(Live {
                claim,
                release_cooldown_epochs: cooldown,
            }),
        })
    }

    fn recorded(claim: Claim, requested: u64, ready: u64) -> Decision {
        decide(Input::Recorded {
            claimer: 1,
            target: 8,
            claim,
            requested_at_epoch: requested,
            ready_at_epoch: ready,
        })
    }

    #[test]
    fn missing_actor_prevents_target_lookup() {
        let actor = |exists| decide(Input::Actor { claimer: 1, target: 8, exists });
        assert_eq!(actor(false), AgentNotFound { claimer: 1 });
        assert_eq!(actor(true), ReadClaim { target: 8 });
    }

    #[test]
    fn absent_or_tombstoned_claim_is_a_rule_denial() {
        assert_eq!(
            decide(Input::Request { claimer: 1, target: 8, epoch: 4, row: None }),
            RuleMissing { target: 8 }
        );
    }

    #[test]
    fn wrong_owner_precedes_duplicate_and_replay_date_checks() {
        assert_eq!(
            request(claim(2, Some(0)), 5, 3),
            RuleOwnerMismatch { target: 8, owner: 2, claimer: 1 }
        );
        assert_eq!(
            recorded(claim(2, Some(0)), 5, 4),
            RecordedOwnerMismatch { target: 8, owner: 2, claimer: 1 }
        );
    }

    #[test]
    fn epoch_zero_is_an_existing_request_even_on_an_exact_retry() {
        let duplicate = AlreadyRequested { target: 8 };
        assert_eq!(request(claim(1, Some(0)), 0, 0), duplicate);
        assert_eq!(recorded(claim(1, Some(0)), 0, 0), duplicate);
        assert_eq!(recorded(claim(1, Some(0)), 9, 8), duplicate);
    }

    #[test]
    fn stored_cooldown_can_be_zero_or_nonstandard() {
        for cooldown in [0, 1, 17] {
            assert_eq!(
                request(claim(1, None), 21, cooldown),
                PrepareRequest {
                    claimer: 1,
                    target: 8,
                    write_key: 8,
                    requested_at_epoch: 21,
                    ready_at_epoch: 21 + cooldown,
                }
            );
        }
    }

    #[test]
    fn cooldown_saturates_without_early_terminal_settlement() {
        let epoch = u64::MAX - 1;
        assert_eq!(
            request(claim(1, None), epoch, 4),
            PrepareRequest {
                claimer: 1,
                target: 8,
                write_key: 8,
                requested_at_epoch: epoch,
                ready_at_epoch: u64::MAX,
            }
        );
    }

    #[test]
    fn replay_preserves_supplied_dates_and_rejects_only_reverse_order() {
        for ready in [6, 71, u64::MAX] {
            assert_eq!(
                recorded(claim(1, None), 6, ready),
                ApplyRecorded {
                    write_key: 8,
                    requested_at_epoch: 6,
                    ready_at_epoch: ready,
                }
            );
        }
        assert_eq!(
            recorded(claim(1, None), 6, 5),
            EpochMismatch { target: 8, requested: 6, ready: 5 }
        );
    }

    #[test]
    fn original_event_target_and_row_write_key_are_independent() {
        let legacy = || Claim { target: 19, ..claim(1, None) };
        assert_eq!(
            request(legacy(), 4, 3),
            PrepareRequest {
                claimer: 1,
                target: 8,
                write_key: 19,
                requested_at_epoch: 4,
                ready_at_epoch: 7,
            }
        );
        assert_eq!(
            recorded(legacy(), 4, 7),
            ApplyRecorded {
                write_key: 19,
                requested_at_epoch: 4,
                ready_at_epoch: 7,
            }
        );
    }
}
