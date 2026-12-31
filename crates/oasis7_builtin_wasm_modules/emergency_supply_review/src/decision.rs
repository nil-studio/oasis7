//! Emergency supply OpenReview and DecideReview. The host binds each step to
//! one command, actor, tick and staged snapshot, retaining governance, metering,
//! owner verification and atomic writes. Lookup failures are not absent rows.
use serde::{Deserialize, Serialize};

const PERIOD: u64 = 120;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    OpenReview {
        reason_ref: String,
    },
    Batch {
        present: bool,
    },
    Need {
        present: bool,
        allocated: bool,
    },
    Demand {
        present: bool,
    },
    Party {
        actor: String,
        beneficiary: String,
        provider: String,
    },
    Window {
        #[serde(deserialize_with = "Option::deserialize")]
        committed_at: Option<u64>,
        now: u64,
    },
    ReviewRow {
        batch_id: String,
        need_id: String,
        row_batch_id: String,
        row_need_id: String,
        #[serde(deserialize_with = "Option::deserialize")]
        decision: Option<bool>,
    },
    ReviewsEnd {
        now: u64,
    },
    DecideReview {
        present: bool,
    },
    Reviewer {
        #[serde(deserialize_with = "Option::deserialize")]
        decision: Option<bool>,
        actor: String,
        reviewer: String,
        reviewer_controller: String,
        provider_controller: String,
        need_controller: String,
    },
    Owner {
        verified: bool,
        cancel_unsettled: bool,
    },
    Allocation {
        #[serde(deserialize_with = "Option::deserialize")]
        amount: Option<i64>,
    },
    Reserved {
        reserved: i64,
        amount: i64,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Denied {
        reason: &'static str,
    },
    ReadBatch,
    ReadAuthorizationThenNeed,
    ReadDemand,
    CheckParty,
    CheckWindow,
    NextReview,
    Opened {
        opened_at: u64,
        deadline: u64,
        decision: Option<bool>,
    },
    ReadBatchThenAuthorizationThenNeed,
    VerifyOwner,
    Upheld {
        decision: bool,
    },
    ReadAllocation,
    ReadReserved {
        amount: i64,
    },
    Cancelled {
        reserved: i64,
        allocation: i64,
        decision: bool,
    },
}

fn deny(reason: &'static str) -> Decision {
    Decision::Denied { reason }
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I};

    match input {
        I::OpenReview { reason_ref } => {
            if reason_ref.is_empty() || reason_ref.len() > 128 {
                deny("invalid_evidence")
            } else {
                ReadBatch
            }
        }
        I::Batch { present: false } => deny("window_closed"),
        // Authorization is an indexed invariant. Read need even for unallocated batches.
        I::Batch { present: true } => ReadAuthorizationThenNeed,
        I::Need { present: false, .. } => deny("need_source_unverifiable"),
        I::Need {
            allocated: false, ..
        } => deny("window_closed"),
        I::Need { .. } => ReadDemand,
        I::Demand { present: false } => deny("window_closed"),
        I::Demand { present: true } => CheckParty,
        I::Party {
            actor,
            beneficiary,
            provider,
        } => {
            if actor == beneficiary || actor == provider {
                CheckWindow
            } else {
                deny("window_closed")
            }
        }
        I::Window { committed_at, now } => {
            let Some(start) = committed_at else {
                return deny("review_blocked");
            };
            match start.checked_add(PERIOD) {
                None => deny("numeric_overflow"),
                Some(end) if now > end => deny("window_closed"),
                Some(_) => NextReview,
            }
        }
        // One row per step in native map order. Stop at the first pending match.
        I::ReviewRow {
            batch_id,
            need_id,
            row_batch_id,
            row_need_id,
            decision,
        } => {
            if batch_id == row_batch_id && need_id == row_need_id && decision.is_none() {
                deny("window_closed")
            } else {
                NextReview
            }
        }
        I::ReviewsEnd { now } => match now.checked_add(PERIOD) {
            Some(deadline) => Opened {
                opened_at: now,
                deadline,
                decision: None,
            },
            None => deny("numeric_overflow"),
        },
        I::DecideReview { present: false } => deny("review_blocked"),
        // All three indexed reads precede even the already-decided check.
        I::DecideReview { present: true } => ReadBatchThenAuthorizationThenNeed,
        I::Reviewer {
            decision,
            actor,
            reviewer,
            reviewer_controller,
            provider_controller,
            need_controller,
        } => {
            if decision.is_some()
                || actor != reviewer
                || reviewer_controller == provider_controller
                || reviewer_controller == need_controller
            {
                deny("missing_authority")
            } else {
                VerifyOwner
            }
        }
        // The native decision checks current controller and owner source, not deadline.
        I::Owner {
            verified,
            cancel_unsettled,
        } => {
            if !verified {
                deny("missing_authority")
            } else if cancel_unsettled {
                ReadAllocation
            } else {
                Upheld { decision: false }
            }
        }
        I::Allocation { amount: None } => deny("review_blocked"),
        I::Allocation {
            amount: Some(amount),
        } => ReadReserved { amount },
        I::Reserved { reserved, amount } => match reserved.checked_sub(amount) {
            Some(next) if next >= 0 => Cancelled {
                reserved: next,
                allocation: 0,
                decision: true,
            },
            _ => deny("numeric_overflow"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input as I, decide, deny};

    #[test]
    fn evidence_uses_bytes_without_trimming() {
        let open = |reason_ref| decide(I::OpenReview { reason_ref });
        assert_eq!(open(String::new()), deny("invalid_evidence"));
        assert_eq!(open(" ".into()), ReadBatch);
        assert_eq!(open("é".repeat(64)), ReadBatch);
        assert_eq!(open("é".repeat(65)), deny("invalid_evidence"));
    }

    #[test]
    fn need_lookup_precedes_allocation_and_demand() {
        let need = |present, allocated| decide(I::Need { present, allocated });
        assert_eq!(decide(I::Batch { present: false }), deny("window_closed"));
        assert_eq!(decide(I::Batch { present: true }), ReadAuthorizationThenNeed);
        assert_eq!(need(false, false), deny("need_source_unverifiable"));
        assert_eq!(need(true, false), deny("window_closed"));
        assert_eq!(need(true, true), ReadDemand);
        assert_eq!(decide(I::Demand { present: false }), deny("window_closed"));
        assert_eq!(decide(I::Demand { present: true }), CheckParty);
    }

    #[test]
    fn only_parties_reach_the_inclusive_window() {
        let party = |actor: &str| {
            decide(I::Party {
                actor: actor.into(),
                beneficiary: "b".into(),
                provider: "p".into(),
            })
        };
        assert_eq!(party("b"), CheckWindow);
        assert_eq!(party("p"), CheckWindow);
        assert_eq!(party("other"), deny("window_closed"));
        let window = |committed_at, now| decide(I::Window { committed_at, now });
        assert_eq!(window(None, 0), deny("review_blocked"));
        assert_eq!(window(Some(u64::MAX), 0), deny("numeric_overflow"));
        assert_eq!(window(Some(3), 123), NextReview);
        assert_eq!(window(Some(3), 124), deny("window_closed"));
    }

    #[test]
    fn duplicates_short_circuit_before_deadline_arithmetic() {
        let row = |batch: &str, need: &str, decision| {
            decide(I::ReviewRow {
                batch_id: "b".into(),
                need_id: "n".into(),
                row_batch_id: batch.into(),
                row_need_id: need.into(),
                decision,
            })
        };
        assert_eq!(row("b", "x", None), NextReview);
        assert_eq!(row("x", "n", None), NextReview);
        assert_eq!(row("b", "n", Some(false)), NextReview);
        assert_eq!(row("b", "n", None), deny("window_closed"));
        assert_eq!(
            decide(I::ReviewsEnd { now: u64::MAX }),
            deny("numeric_overflow")
        );
        assert_eq!(
            decide(I::ReviewsEnd { now: 17 }),
            Opened {
                opened_at: 17,
                deadline: 137,
                decision: None,
            }
        );
    }

    #[test]
    fn reviewer_conflicts_stop_before_owner_lookup() {
        let lookup = |present| decide(I::DecideReview { present });
        assert_eq!(lookup(false), deny("review_blocked"));
        assert_eq!(lookup(true), ReadBatchThenAuthorizationThenNeed);
        let check = |decision, actor: &str, controller: &str| {
            decide(I::Reviewer {
                decision,
                actor: actor.into(),
                reviewer: "r".into(),
                reviewer_controller: controller.into(),
                provider_controller: "p".into(),
                need_controller: "n".into(),
            })
        };
        let denied = deny("missing_authority");
        assert_eq!(check(Some(false), "r", "c"), denied);
        assert_eq!(check(Some(true), "r", "c"), denied);
        assert_eq!(check(None, "x", "c"), denied);
        assert_eq!(check(None, "r", "p"), denied);
        assert_eq!(check(None, "r", "n"), denied);
        assert_eq!(check(None, "r", "c"), VerifyOwner);
    }

    #[test]
    fn only_verified_cancellation_reads_allocation() {
        let owner = |verified, cancel_unsettled| {
            decide(I::Owner {
                verified,
                cancel_unsettled,
            })
        };
        assert_eq!(owner(false, true), deny("missing_authority"));
        assert_eq!(owner(false, false), deny("missing_authority"));
        assert_eq!(owner(true, false), Upheld { decision: false });
        assert_eq!(owner(true, true), ReadAllocation);
        let amount = |amount| decide(I::Allocation { amount });
        assert_eq!(amount(None), deny("review_blocked"));
        assert_eq!(amount(Some(0)), ReadReserved { amount: 0 });
    }

    #[test]
    fn cancellation_is_checked_before_clearing_the_allocation() {
        let cancel = |reserved, amount| decide(I::Reserved { reserved, amount });
        let done = |reserved| Cancelled {
            reserved,
            allocation: 0,
            decision: true,
        };
        assert_eq!(cancel(17, 6), done(11));
        assert_eq!(cancel(6, 6), done(0));
        assert_eq!(cancel(3, 0), done(3));
        assert_eq!(cancel(0, -1), done(1));
        assert_eq!(cancel(0, 1), deny("numeric_overflow"));
        assert_eq!(cancel(i64::MIN, 1), deny("numeric_overflow"));
        assert_eq!(cancel(i64::MAX, -1), deny("numeric_overflow"));
    }
}
