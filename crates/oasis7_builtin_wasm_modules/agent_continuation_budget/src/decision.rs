//! Continuation budget policy, separate from the host execution meter.
//! Bind steps to one operation, clock, wake, continuation and proposal.
//! Pass each raw unit intact within the 65,536-byte call envelope.
//! The host checks authority, context, evidence and in-flight bindings,
//! validates each transition, refreshes digests and commits atomically.
//! Failed reads, calls, transitions or queue operations abort the plan.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Scheduled,
    Pending,
    Waking,
    Consumed,
    Completed,
    Cancelled,
    Invalidated,
    Expired,
    Rejected,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
    Accepted,
    Pending,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    // After service ownership checks, before the inner continuation lookup.
    StartConsume {
        spent: u64,
    },
    // Resume after all live checks and the bound transaction row reread.
    Consume {
        status: Status,
        remaining: u64,
        spent: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        next_wake_tick: Option<u64>,
    },
    // Only after deactivation, rescheduling and a successful try_enqueue.
    Enqueued {
        disposition: Disposition,
    },
    // ResumeWake and HandoffWake share this gate after initial context checks.
    Replan {
        status: Status,
        remaining: u64,
        spent: u64,
        unit: String,
        proposed_unit: String,
        proposed: u64,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    ReadContinuation,
    ContinuationBudgetAmountInvalid,
    ContinuationBudgetExhausted,
    ContinuationTerminal,
    ContinuationBudgetNonMonotonic,
    // Enter Waking if needed, apply the debit once and transition to Consumed.
    // Complete before deactivation, or deactivate before scheduling again.
    Complete {
        enter_waking: bool,
        terminal_disposition: &'static str,
    },
    // Reuse the exact wake at world time with reason budget_remaining.
    Requeue {
        enter_waking: bool,
        remaining: u64,
        next_wake_tick: u64,
    },
    KeepScheduled,
    MarkPending,
    // Recheck the proposal context before transitioning the old row.
    // Its remaining value is distinct from the next proposal's budget.
    ReadReplanContext {
        enter_waking: bool,
        remaining: u64,
    },
}

fn enter_waking(status: Status) -> Option<bool> {
    match status {
        Status::Scheduled | Status::Pending => Some(true),
        Status::Waking => Some(false),
        _ => None,
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::StartConsume { spent: 0 } | Input::Consume { spent: 0, .. } => {
            ContinuationBudgetAmountInvalid
        }
        Input::StartConsume { .. } => ReadContinuation,
        Input::Consume {
            status,
            remaining,
            spent,
            next_wake_tick,
        } => {
            let Some(remaining) = remaining.checked_sub(spent) else {
                return ContinuationBudgetExhausted;
            };
            let Some(enter_waking) = enter_waking(status) else {
                return ContinuationTerminal;
            };
            if remaining == 0 {
                Complete {
                    enter_waking,
                    terminal_disposition: "budget_exhausted",
                }
            } else {
                Requeue {
                    enter_waking,
                    remaining,
                    next_wake_tick: next_wake_tick.unwrap_or(u64::MAX),
                }
            }
        }
        Input::Enqueued { disposition } => match disposition {
            Disposition::Accepted => KeepScheduled,
            Disposition::Pending => MarkPending,
        },
        Input::Replan {
            status,
            remaining,
            spent,
            unit,
            proposed_unit,
            proposed,
        } => {
            let Some(enter_waking) = enter_waking(status) else {
                return ContinuationTerminal;
            };
            if spent == 0 || spent > remaining {
                return ContinuationBudgetExhausted;
            }
            let remaining = remaining - spent;
            if proposed_unit != unit || proposed > remaining {
                return ContinuationBudgetNonMonotonic;
            }
            // Zero proposals still reach context validation and later admission.
            ReadReplanContext {
                enter_waking,
                remaining,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision, Decision::*, Disposition, Input, Status, Status::*, decide};

    fn consume(status: Status, remaining: u64, spent: u64, tick: Option<u64>) -> Decision {
        decide(Input::Consume {
            status,
            remaining,
            spent,
            next_wake_tick: tick,
        })
    }

    fn replan(status: Status, spent: u64, unit: &str, proposed: u64) -> Decision {
        decide(Input::Replan {
            status,
            remaining: 9,
            spent,
            unit: "steps".into(),
            proposed_unit: unit.into(),
            proposed,
        })
    }

    #[test]
    fn consume_checks_amount_before_reads_and_exhaustion_before_status() {
        let invalid = ContinuationBudgetAmountInvalid;
        assert_eq!(decide(Input::StartConsume { spent: 0 }), invalid);
        assert_eq!(decide(Input::StartConsume { spent: 1 }), ReadContinuation);
        assert_eq!(consume(Consumed, 1, 0, None), invalid);
        assert_eq!(consume(Rejected, 0, 1, None), ContinuationBudgetExhausted);
        for status in [Consumed, Completed, Cancelled, Invalidated, Expired, Rejected] {
            assert_eq!(consume(status, 2, 1, None), ContinuationTerminal);
        }
    }

    #[test]
    fn exact_debit_completes_without_queueing() {
        for status in [Scheduled, Pending, Waking] {
            let expected = Complete {
                enter_waking: !matches!(status, Waking),
                terminal_disposition: "budget_exhausted",
            };
            assert_eq!(consume(status, u64::MAX, u64::MAX, None), expected);
        }
    }

    #[test]
    fn partial_debit_preserves_zero_tick_and_defaults_only_absence() {
        for tick in [None, Some(0), Some(4)] {
            let expected = Requeue {
                enter_waking: false,
                remaining: u64::MAX - 1,
                next_wake_tick: tick.unwrap_or(u64::MAX),
            };
            assert_eq!(consume(Waking, u64::MAX, 1, tick), expected);
        }
    }

    #[test]
    fn only_backpressure_marks_the_rescheduled_row_pending() {
        let after = |disposition| decide(Input::Enqueued { disposition });
        assert_eq!(after(Disposition::Accepted), KeepScheduled);
        assert_eq!(after(Disposition::Pending), MarkPending);
    }

    #[test]
    fn replan_checks_status_then_spend_then_raw_units_and_ceiling() {
        assert_eq!(replan(Consumed, 0, "ticks", 10), ContinuationTerminal);
        for spent in [0, 10, u64::MAX] {
            let result = replan(Scheduled, spent, "ticks", 10);
            assert_eq!(result, ContinuationBudgetExhausted);
        }
        for (unit, value) in [("steps ", 1), ("ticks", 0), ("steps", 7)] {
            let result = replan(Pending, 3, unit, value);
            assert_eq!(result, ContinuationBudgetNonMonotonic);
        }
    }

    #[test]
    fn replan_never_admits_the_proposal_or_completes_the_old_row() {
        for (spent, proposed) in [(3, 6), (3, 2), (9, 0)] {
            let expected = ReadReplanContext {
                enter_waking: true,
                remaining: 9 - spent,
            };
            assert_eq!(replan(Scheduled, spent, "steps", proposed), expected);
        }
    }
}
