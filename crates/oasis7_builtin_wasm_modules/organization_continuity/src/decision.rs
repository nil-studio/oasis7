//! Decisions at the organization census read boundaries. World ticks
//! cover availability. Only the certified continuity clock ages cases.
//! The host validates proofs, holds the selected row and builds commands.
use serde::{Deserialize, Serialize};

const PERIOD: u64 = 1_440;
const NOTICE: u64 = 7 * PERIOD;
const INACTIVITY: u64 = 30 * PERIOD;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Coverage {
        now: u64,
        accounted_through: u64,
    },
    Availability {
        current_certified_binding: bool,
        writes: bool,
        notice: bool,
        remedy: bool,
    },
    Catalogue {
        has_sources: bool,
    },
    Watermark {
        started: bool,
        paused: bool,
        complete_through: u64,
        now: u64,
    },
    Dormancy {
        clock: u64,
        observation_start: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        latest_activity: Option<u64>,
    },
    AwaitingNotice {},
    Notice {
        clock: u64,
        resumed: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        notified: Option<u64>,
    },
    Protection {
        clock: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        candidate_window: Option<u64>,
    },
    CandidateCollection {
        clock: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        protection_end: Option<u64>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    FinalizeUnknown,
    CheckAvailability,
    ReadClockAndCase,
    ReadCatalogue,
    EvidenceComplete,
    OpenDormancy,
    PublishNotice,
    Advance,
    Skip,
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    let due = match input {
        Input::Coverage {
            now,
            accounted_through,
        } => {
            return if accounted_through < now {
                FinalizeUnknown
            } else {
                CheckAvailability
            };
        }
        Input::Availability {
            current_certified_binding,
            writes,
            notice,
            remedy,
        } => {
            return if current_certified_binding && writes && notice && remedy {
                ReadClockAndCase
            } else {
                Skip
            };
        }
        Input::Catalogue { has_sources } => {
            return if has_sources { EvidenceComplete } else { Skip };
        }
        Input::Watermark {
            started,
            paused,
            complete_through,
            now,
        } => {
            return if started && !paused && complete_through >= now {
                ReadCatalogue
            } else {
                Skip
            };
        }
        Input::Dormancy {
            clock,
            observation_start,
            latest_activity,
        } => {
            let since = observation_start.max(latest_activity.unwrap_or_default());
            return if clock.saturating_sub(since) >= INACTIVITY {
                OpenDormancy
            } else {
                Skip
            };
        }
        Input::AwaitingNotice {} => return PublishNotice,
        Input::Notice {
            clock,
            resumed,
            notified,
        } => resumed || clock >= notified.unwrap_or(clock).saturating_add(NOTICE),
        Input::Protection {
            clock,
            candidate_window,
        } => candidate_window.is_some_and(|start| clock >= start),
        Input::CandidateCollection {
            clock,
            protection_end,
        } => protection_end.is_some_and(|end| clock >= end),
    };
    if due { Advance } else { Skip }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::{INACTIVITY, Input, NOTICE, decide};

    #[test]
    fn missing_coverage_precedes_availability_and_remedy_is_required() {
        for (accounted_through, expected) in [(4, FinalizeUnknown), (5, CheckAvailability)] {
            let input = Input::Coverage {
                now: 5,
                accounted_through,
            };
            assert_eq!(decide(input), expected);
        }
        for (remedy, expected) in [(false, Skip), (true, ReadClockAndCase)] {
            let input = Input::Availability {
                current_certified_binding: true,
                writes: true,
                notice: true,
                remedy,
            };
            assert_eq!(decide(input), expected);
        }
    }

    #[test]
    fn evidence_and_idle_clock_boundaries() {
        for (has_sources, expected) in [(true, EvidenceComplete), (false, Skip)] {
            assert_eq!(decide(Input::Catalogue { has_sources }), expected);
        }
        for (started, paused, now, expected) in [
            (false, false, 10, Skip),
            (true, true, 10, Skip),
            (true, false, 11, Skip),
            (true, false, 10, ReadCatalogue),
        ] {
            let input = Input::Watermark {
                started,
                paused,
                complete_through: 10,
                now,
            };
            assert_eq!(decide(input), expected);
        }
        let check = |clock, latest_activity| {
            decide(Input::Dormancy {
                clock,
                observation_start: 10,
                latest_activity,
            })
        };
        assert_eq!(check(9 + INACTIVITY, None), Skip);
        assert_eq!(check(10 + INACTIVITY, Some(8)), OpenDormancy);
        assert_eq!(check(10 + INACTIVITY, Some(11)), Skip);
        assert_eq!(check(11 + INACTIVITY, Some(11)), OpenDormancy);
        assert_eq!(check(0, Some(u64::MAX)), Skip);
    }

    #[test]
    fn resumption_and_notice_deadline_use_certified_time() {
        let check = |clock, notified, resumed| {
            decide(Input::Notice {
                clock,
                notified,
                resumed,
            })
        };
        assert_eq!(decide(Input::AwaitingNotice {}), PublishNotice);
        assert_eq!(check(1, None, true), Advance);
        assert_eq!(check(1 + NOTICE, None, false), Skip);
        assert_eq!(check(NOTICE, Some(1), false), Skip);
        assert_eq!(check(1 + NOTICE, Some(1), false), Advance);
        assert_eq!(check(u64::MAX, Some(u64::MAX), false), Advance);
    }

    #[test]
    fn optional_windows_do_not_default_to_zero() {
        for (deadline, due) in [(None, Skip), (Some(6), Skip), (Some(5), Advance)] {
            let protection = Input::Protection {
                clock: 5,
                candidate_window: deadline,
            };
            let collection = Input::CandidateCollection {
                clock: 5,
                protection_end: deadline,
            };
            assert_eq!(decide(protection), due);
            assert_eq!(decide(collection), due);
        }
    }
}
