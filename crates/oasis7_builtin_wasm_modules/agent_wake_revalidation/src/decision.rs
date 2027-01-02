//! Revalidate an already selected live wake before a debit or handoff.
//! Start after caller-specific authority, existence and context checks.
//! Bind every step to the exact paid snapshot, continuation and prior step.
//! The host evaluates all original conditions, computes the effective reorg
//! epoch and state root, and interns whole digests injectively. Zero is a
//! valid handle. Never truncate a digest, compare prefixes or accept a
//! selected evaluation as the live evaluation.
//!
//! Only native evaluator/root errors map to Unavailable/HeadError. Abort on
//! failed guest calls, missing bindings, read budget errors or cancellation.
//! Selection is a key lookup in the evaluations object. A present JSON null
//! is still a hit. After a successful root read, pass null for missing or
//! mistyped fields (as_str for digests and as_u64 for the tick).
//!
//! Terminate requests the original atomic rejection path. Reread the exact
//! in-flight wake and continuation, respect already-terminal rows, validate
//! the transition, deactivate and persist before returning the error. Keep
//! nested resume cleanup. RecheckBinding still requires a fresh transactional
//! scheduler lookup, wake binding validation and a reread of the continuation.
//! Replan also checks proposal context before opening that transaction.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Evaluation {
    Ready,
    Pending,
    Expired,
    Other,
    Unavailable,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Clock {
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        valid_until: Option<u64>,
    },
    Evaluated {
        status: Evaluation,
    },
    Epoch {
        continuation: u64,
        current: u64,
    },
    Selection {
        found: bool,
    },
    HeadError,
    Head {
        current: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        selected: Option<u64>,
    },
    Tick {
        live: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        selected: Option<u64>,
    },
    EvaluationDigest {
        live: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        selected: Option<u64>,
    },
    ConditionsDigest {
        live: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        selected: Option<u64>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Terminal {
    Expired,
    Rejected,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    EvaluateConditions,
    ReadEpoch,
    ReadSelection,
    ComputeHead,
    ReadTick,
    ReadEvaluationDigest,
    ReadConditionsDigest,
    RecheckBinding,
    Terminate {
        status: Terminal,
        reason: &'static str,
    },
}

const EXPIRED: Decision = Decision::Terminate {
    status: Terminal::Expired,
    reason: "cognition_continuation_expired",
};
const STALE: Decision = Decision::Terminate {
    status: Terminal::Rejected,
    reason: "cognition_wake_evidence_stale",
};

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Clock { now, valid_until } => {
            if valid_until.is_some_and(|end| now > end) {
                EXPIRED
            } else {
                EvaluateConditions
            }
        }
        I::Evaluated { status } => match status {
            Evaluation::Ready => ReadEpoch,
            Evaluation::Expired => EXPIRED,
            Evaluation::Pending | Evaluation::Unavailable | Evaluation::Other => STALE,
        },
        I::Epoch {
            continuation,
            current,
        } => {
            if continuation != current {
                STALE
            } else {
                ReadSelection
            }
        }
        I::Selection { found: false } => Terminate {
            status: Terminal::Rejected,
            reason: "cognition_wake_evaluation_missing",
        },
        I::Selection { found: true } => ComputeHead,
        I::Head { current, selected } if selected == Some(current) => ReadTick,
        I::Tick { live, selected } if selected == Some(live) => ReadEvaluationDigest,
        I::EvaluationDigest { live, selected } if selected == Some(live) => ReadConditionsDigest,
        I::ConditionsDigest { live, selected } if selected == Some(live) => RecheckBinding,
        I::HeadError
        | I::Head { .. }
        | I::Tick { .. }
        | I::EvaluationDigest { .. }
        | I::ConditionsDigest { .. } => STALE,
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::Input as I;
    use super::*;
    use serde_json::json;

    #[test]
    fn deadline_is_inclusive_without_increment() {
        let clock = |now, valid_until| decide(I::Clock { now, valid_until });
        assert_eq!(clock(5, Some(4)), EXPIRED);
        assert_eq!(clock(4, Some(4)), EvaluateConditions);
        assert_eq!(clock(u64::MAX, Some(u64::MAX)), EvaluateConditions);
        assert_eq!(clock(u64::MAX, None), EvaluateConditions);
    }

    #[test]
    fn readiness_is_required_before_reading_the_epoch() {
        let eval = |status| decide(I::Evaluated { status });
        assert_eq!(eval(Evaluation::Expired), EXPIRED);
        assert_eq!(eval(Evaluation::Ready), ReadEpoch);
        assert_eq!(eval(Evaluation::Pending), STALE);
        assert_eq!(eval(Evaluation::Other), STALE);
        assert_eq!(eval(Evaluation::Unavailable), STALE);
    }

    #[test]
    fn reorg_invalidates_an_otherwise_ready_wake() {
        let check = |current| {
            decide(I::Epoch {
                continuation: 7,
                current,
            })
        };
        assert_eq!(check(6), STALE);
        assert_eq!(check(7), ReadSelection);
        assert_eq!(check(8), STALE);
    }

    #[test]
    fn missing_selection_is_distinct_from_a_null_row() {
        assert_eq!(
            decide(I::Selection { found: false }),
            Terminate {
                status: Terminal::Rejected,
                reason: "cognition_wake_evaluation_missing",
            }
        );
        assert_eq!(decide(I::Selection { found: true }), ComputeHead);
        assert_eq!(decide(I::HeadError), STALE);
    }

    #[test]
    fn missing_head_and_wrong_head_stop_before_tick() {
        let head = |selected| {
            decide(I::Head {
                current: 0,
                selected,
            })
        };
        assert_eq!(head(None), STALE);
        assert_eq!(head(Some(1)), STALE);
        assert_eq!(head(Some(0)), ReadTick);
    }

    #[test]
    fn compare_exact_live_evaluation_tick() {
        let tick = |selected| decide(I::Tick { live: 8, selected });
        assert_eq!(tick(Some(8)), ReadEvaluationDigest);
        for value in [None, Some(7), Some(9)] {
            assert_eq!(tick(value), STALE);
        }
    }

    #[test]
    fn evaluation_and_conditions_are_both_required() {
        let evaluation = |selected| decide(I::EvaluationDigest { live: 3, selected });
        let conditions = |selected| decide(I::ConditionsDigest { live: 4, selected });
        assert_eq!(evaluation(None), STALE);
        assert_eq!(evaluation(Some(4)), STALE);
        assert_eq!(evaluation(Some(3)), ReadConditionsDigest);
        assert_eq!(conditions(None), STALE);
        assert_eq!(conditions(Some(3)), STALE);
        assert_eq!(conditions(Some(4)), RecheckBinding);
    }

    #[test]
    fn missing_input_is_not_a_negative_lookup() {
        for row in [
            json!({"kind":"clock","now":1}),
            json!({"kind":"head","current":1}),
            json!({"kind":"conditions_digest","live":4}),
            json!({"kind":"selection","found":true,"allow":true}),
        ] {
            assert!(serde_json::from_value::<I>(row).is_err());
        }
    }

    #[test]
    fn stale_evidence_never_requests_a_budget_debit() {
        let action = json!({"kind":"evaluation_digest","live":2,"selected":1});
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let out = decide(serde_cbor::from_slice(&bytes).unwrap());
        let rejection = json!({
            "kind":"terminate","status":"rejected","reason":"cognition_wake_evidence_stale"
        });
        assert_eq!(serde_json::to_value(out).unwrap(), rejection);
    }
}
