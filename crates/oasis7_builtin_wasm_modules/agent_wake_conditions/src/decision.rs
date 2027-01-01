//! Schedule uses validated, canonical conditions. Evaluate also requires the
//! original committed context enrichment before visiting conditions.
//! Bind every step to one paid snapshot, condition index and previous output.
//! The host keeps scheme, limits, evidence sources, digests and publication.
//! Schedule reads only the optional time on each condition, never evidence.
//! Evaluate starts Ready. Clock uses the evaluation tick. The predicate
//! world.logical_tick uses state time. Visit every row, even after expiry.
//!
//! Reference uses the corresponding event or receipt set, then ReadGc checks
//! that same key. ReadFallback alone permits the empty subject at the same
//! path. Missing is null. An existing invalid CBOR value is Malformed, never
//! missing. A failed paid read aborts the entire evaluation.
//!
//! Bind text keys injectively to exact decoded strings, without normalization.
//! Expected values are validated u64 clocks, i64 resources, i64 coordinate
//! pairs or text. BelowRange covers actual CBOR integers below i64::MIN.
//! Other covers all other decoded values, including floats. They sort after
//! integers by CBOR major type and cannot equal any legal nonnumeric operand.
//! Float versus float is unreachable. Never decode arbitrary CBOR trees here.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    index: u8,
    total: u8,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Ready,
    Pending,
    Expired,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    Eq,
    Neq,
    Lt,
    Lte,
    Gt,
    Gte,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Value {
    Signed { n: i64 },
    Unsigned { n: u64 },
    Position { xy: [i64; 2] },
    Text { key: u64 },
    BelowRange {},
    Other {},
    Malformed {},
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Check {
    Clock {
        tick: u64,
        at: u64,
    },
    Reference {
        present: bool,
    },
    Gc {
        present: bool,
        collected: bool,
    },
    Predicate {
        op: Op,
        expected: Value,
        fallback: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        actual: Option<Value>,
    },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Schedule {
        row: Row,
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        derived: Option<u64>,
        #[serde(deserialize_with = "Option::deserialize")]
        at: Option<u64>,
    },
    Evaluate {
        row: Row,
        prior: Status,
        check: Check,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidInput,
    ScheduleNext {
        index: u8,
        derived: Option<u64>,
    },
    Scheduled {
        next_wake_tick: Option<u64>,
    },
    ReadGc {
        present: bool,
    },
    ReadFallback,
    Next {
        index: u8,
        prior: Status,
    },
    Verdict {
        status: Status,
        reason: &'static str,
    },
}

impl Value {
    fn allowed(self, op: Op) -> bool {
        match self {
            Self::Signed { .. } | Self::Unsigned { .. } => true,
            Self::Position { .. } | Self::Text { .. } => matches!(op, Op::Eq | Op::Neq),
            _ => false,
        }
    }

    fn integer(self) -> Option<i128> {
        match self {
            Self::Signed { n } => Some(i128::from(n)),
            Self::Unsigned { n } => Some(i128::from(n)),
            _ => None,
        }
    }

    fn satisfies(self, op: Op, expected: Self) -> bool {
        use std::cmp::Ordering::{Equal, Greater, Less};
        if matches!(self, Self::Malformed {}) {
            return false;
        }
        let Some(target) = expected.integer() else {
            return match op {
                Op::Eq => self == expected,
                Op::Neq => self != expected,
                _ => false,
            };
        };
        let order = match self {
            Self::BelowRange {} => Less,
            _ => self.integer().map_or(Greater, |n| n.cmp(&target)),
        };
        match op {
            Op::Eq => order == Equal,
            Op::Neq => order != Equal,
            Op::Lt => order == Less,
            Op::Lte => order != Greater,
            Op::Gt => order == Greater,
            Op::Gte => order != Less,
        }
    }
}

impl Row {
    fn valid(self) -> bool {
        self.index < self.total && self.total <= 16
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Status::*;
    let (row, prior, check) = match input {
        Input::Schedule {
            row,
            now,
            derived,
            at,
        } => {
            if !row.valid() || derived.is_some_and(|tick| row.index == 0 || tick < now) {
                return InvalidInput;
            }
            let derived = derived.max(at.map(|tick| now.max(tick)));
            return if row.index + 1 == row.total {
                Scheduled {
                    next_wake_tick: derived,
                }
            } else {
                ScheduleNext {
                    index: row.index + 1,
                    derived,
                }
            };
        }
        Input::Evaluate { row, prior, check } => (row, prior, check),
    };
    if !row.valid() || (row.index == 0 && prior != Ready) {
        return InvalidInput;
    }
    let (met, expired) = match check {
        Check::Clock { tick, at } => (tick >= at, false),
        Check::Reference { present } => return ReadGc { present },
        Check::Gc { present, collected } => (present, collected),
        Check::Predicate {
            op,
            expected,
            fallback,
            actual,
        } => {
            if !expected.allowed(op) {
                return InvalidInput;
            }
            if !fallback && actual.is_none() {
                return ReadFallback;
            }
            (actual.is_some_and(|v| v.satisfies(op, expected)), false)
        }
    };
    let status = if expired || prior == Expired {
        Expired
    } else if !met || prior == Pending {
        Pending
    } else {
        Ready
    };
    if row.index + 1 < row.total {
        return Next {
            index: row.index + 1,
            prior: status,
        };
    }
    let reason = match status {
        Ready => "condition_met",
        Pending => "condition_not_met",
        Expired => "wake_condition_expired",
    };
    Verdict { status, reason }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::Op::*;
    use super::Status::*;
    use super::Value::*;
    use super::*;
    use serde_json::json;

    const ONE: Row = Row { index: 0, total: 1 };
    const YES: Decision = Verdict {
        status: Ready,
        reason: "condition_met",
    };
    const NO: Decision = Verdict {
        status: Pending,
        reason: "condition_not_met",
    };
    const GONE: Decision = Verdict {
        status: Expired,
        reason: "wake_condition_expired",
    };

    fn evaluate(row: Row, prior: Status, check: Check) -> Decision {
        decide(Input::Evaluate { row, prior, check })
    }

    fn predicate(op: Op, expected: Value, actual: Option<Value>, fallback: bool) -> Decision {
        let check = Check::Predicate {
            op,
            expected,
            fallback,
            actual,
        };
        evaluate(ONE, Ready, check)
    }

    #[test]
    fn schedule_is_untimed_or_latest_clamped_tick() {
        let schedule = |row, derived, at| {
            decide(Input::Schedule {
                row,
                now: 9,
                derived,
                at,
            })
        };
        let done = |next_wake_tick| Scheduled { next_wake_tick };
        assert_eq!(schedule(ONE, None, None), done(None));
        assert_eq!(schedule(ONE, None, Some(2)), done(Some(9)));
        let first = Row { index: 0, total: 2 };
        let last = Row { index: 1, total: 2 };
        let derived = Some(u64::MAX);
        assert_eq!(
            schedule(first, None, derived),
            ScheduleNext { index: 1, derived }
        );
        assert_eq!(schedule(last, derived, Some(10)), done(derived));
        assert_eq!(schedule(last, derived, None), done(derived));
        assert_eq!(schedule(last, Some(8), None), InvalidInput);
    }

    #[test]
    fn pending_does_not_mask_a_later_collected_reference() {
        let clock = Check::Clock { tick: 9, at: 10 };
        let first = Row { index: 0, total: 2 };
        let last = Row { index: 1, total: 2 };
        assert_eq!(
            evaluate(first, Ready, clock),
            Next {
                index: 1,
                prior: Pending,
            }
        );
        for present in [true, false] {
            let lookup = Check::Reference { present };
            assert_eq!(evaluate(last, Pending, lookup), ReadGc { present });
            let gc = |collected| Check::Gc { present, collected };
            assert_eq!(evaluate(last, Pending, gc(true)), GONE);
            assert_eq!(evaluate(last, Pending, gc(false)), NO);
            let expected = if present { YES } else { NO };
            assert_eq!(evaluate(ONE, Ready, gc(false)), expected);
        }
    }

    #[test]
    fn expiry_still_advances_and_clock_equality_is_ready() {
        let gc = Check::Gc {
            present: true,
            collected: true,
        };
        let first = Row { index: 0, total: 2 };
        let last = Row { index: 1, total: 2 };
        assert_eq!(
            evaluate(first, Ready, gc),
            Next {
                index: 1,
                prior: Expired,
            }
        );
        let clock = || Check::Clock { tick: 9, at: 9 };
        assert_eq!(evaluate(last, Expired, clock()), GONE);
        assert_eq!(evaluate(ONE, Ready, clock()), YES);
    }

    #[test]
    fn only_absence_authorizes_fallback_even_for_inequality() {
        let key = Text { key: 2 };
        let test = |actual, fallback| predicate(Neq, key, actual, fallback);
        assert_eq!(test(None, false), ReadFallback);
        assert_eq!(test(None, true), NO);
        assert_eq!(test(Some(Malformed {}), false), NO);
        assert_eq!(test(Some(key), false), NO);
        assert_eq!(test(Some(Text { key: 3 }), false), YES);
        assert_eq!(test(Some(Unsigned { n: 0 }), true), YES);
    }

    #[test]
    fn compare_signed_resources_and_unsigned_ticks_without_rounding() {
        let low = Signed { n: i64::MIN };
        let high = Unsigned { n: u64::MAX };
        let test = |op, expected, actual| predicate(op, expected, Some(actual), false);
        assert_eq!(test(Lt, high, low), YES);
        assert_eq!(test(Gt, low, high), YES);
        assert_eq!(test(Gte, high, high), YES);
        assert_eq!(test(Lte, low, low), YES);
        assert_eq!(test(Eq, Signed { n: 1 }, Unsigned { n: 1 }), YES);
        assert_eq!(test(Neq, high, high), NO);
        assert_eq!(test(Lt, low, BelowRange {}), YES);
        assert_eq!(test(Gt, high, Other {}), YES);
        assert_eq!(test(Lt, Signed { n: -1 }, Signed { n: -2 }), YES);
    }

    #[test]
    fn positions_are_exact_and_other_shapes_are_not_expected_values() {
        let xy = [i64::MIN, i64::MAX];
        let here = Position { xy };
        let there = Position { xy: [xy[1], xy[0]] };
        assert_eq!(predicate(Eq, here, Some(here), false), YES);
        assert_eq!(predicate(Neq, here, Some(there), false), YES);
        assert_eq!(predicate(Lt, here, Some(there), false), InvalidInput);
        assert_eq!(predicate(Gt, Text { key: 1 }, None, false), InvalidInput);
        assert_eq!(predicate(Eq, Other {}, None, false), InvalidInput);
    }

    #[test]
    fn bounds_and_initial_accumulator_fail_closed() {
        let test = |index, total, prior| {
            let row = Row { index, total };
            evaluate(row, prior, Check::Clock { tick: 0, at: 0 })
        };
        assert_eq!(test(0, 0, Ready), InvalidInput);
        assert_eq!(test(0, 1, Pending), InvalidInput);
        assert_eq!(test(15, 16, Ready), YES);
        assert_eq!(test(16, 16, Ready), InvalidInput);
        assert_eq!(test(0, 17, Ready), InvalidInput);
    }

    #[test]
    fn strict_private_wire_requires_explicit_absence() {
        let mut input = json!({
            "kind":"evaluate","row":{"index":0,"total":1},"prior":"ready",
            "check":{"kind":"predicate","op":"gte","fallback":false,
                     "expected":{"kind":"signed","n":4}}
        });
        assert!(serde_json::from_value::<Input>(input.clone()).is_err());
        input["check"]["actual"] = json!(null);
        let run = |value| {
            let bytes = serde_cbor::to_vec(&value).unwrap();
            decide(serde_cbor::from_slice(&bytes).unwrap())
        };
        assert_eq!(run(input.clone()), ReadFallback);
        input["check"]["actual"] = json!({"kind":"signed","n":4});
        assert_eq!(run(input.clone()), YES);
        input["check"]["actual"]["override"] = json!(true);
        assert!(serde_json::from_value::<Input>(input).is_err());
    }
}
