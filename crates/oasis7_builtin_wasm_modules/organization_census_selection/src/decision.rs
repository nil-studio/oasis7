//! Private selection between organization.continuity availability and
//! phase or dormancy checks. One immutable, metered census per registration.
//! Keys intern exact strings. Never compare handles for ordering. Row key
//! means the original outer case key, not the embedded case id. Bind all
//! continuations to this registration and the same latest effective rows.
//!
//! Hot walks sorted values and stops at the first live case. Paged visits
//! all rows including staged changes. For each competing row supply the
//! native ordering of its original key against the retained one. Preserve
//! all comparison charges. Null row means exhaustion, not a failed lookup.
//! Route a selected dormancy case through the existing evidence checks.
//! Never fall through from a selected but ineligible case to new dormancy.
//!
//! Only a vacant census with complete evidence and a valid manifest enters
//! Activity. Keep the native manifest and registration lookups. Paged uses
//! the outer key for evidence but the embedded id for the clock index. No
//! indexed registration means no certified activity. Iterate the original
//! effective order after staged overwrites. Preserve the latest source even
//! if its clock precedes observation start. This is NOT case admission's
//! ordering by world tick and source reference.
//!
//! The host retains funding, clock proofs, command construction and replay.
//! Revalidate on the subsequent command snapshot. Failure aborts the scan.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lane {
    Hot,
    Paged,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    AwaitingNotice,
    Notice,
    Protection,
    CandidateCollection,
    Protected,
    Disposition,
    Resolved,
    Cancelled,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Case {
    key: Key,
    organization: Key,
    dormancy: bool,
    phase: Phase,
}

impl Case {
    fn live(self, organization: Key) -> bool {
        self.organization == organization
            && !matches!(self.phase, Phase::Resolved | Phase::Cancelled)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Activity {
    clock: u64,
    source: Key,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    source: Key,
    world_tick: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Window {
    Skip,
    OpenDormancy,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Visit {
        lane: Lane,
        organization: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        first: Option<Case>,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Case>,
    },
    Compare {
        first: Case,
        candidate: Case,
        precedes: bool,
    },
    Activity {
        through: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        latest: Option<Activity>,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Receipt>,
    },
    Clock {
        #[serde(deserialize_with = "Option::deserialize")]
        latest: Option<Activity>,
        source: Key,
        clock: u64,
        covered: bool,
    },
    Trigger {
        window: Window,
        #[serde(deserialize_with = "Option::deserialize")]
        latest: Option<Activity>,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidCursor,
    NextCase { first: Option<Case> },
    CompareKeys { first: Case, candidate: Case },
    CheckEvidence { case: Option<Case> },
    CheckPhase { case: Case },
    NextActivity { latest: Option<Activity> },
    ReadClock {
        latest: Option<Activity>,
        source: Key,
        tick: u64,
    },
    CheckWindow { latest: Option<Activity> },
    Propose { trigger: Option<Key> },
    Skip,
}

fn selected(case: Option<Case>) -> Decision {
    match case {
        Some(row) if !row.dormancy => Decision::CheckPhase { case: row },
        _ => Decision::CheckEvidence { case },
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Visit {
            lane,
            organization,
            first,
            row,
        } => {
            if first.is_some_and(|c| !c.live(organization) || matches!(lane, Lane::Hot)) {
                return InvalidCursor;
            }
            let Some(candidate) = row else {
                return selected(first);
            };
            if !candidate.live(organization) {
                return NextCase { first };
            }
            match (lane, first) {
                (Lane::Hot, _) => selected(Some(candidate)),
                (Lane::Paged, None) => NextCase {
                    first: Some(candidate),
                },
                (Lane::Paged, Some(first)) => CompareKeys { first, candidate },
            }
        }
        I::Compare {
            first,
            candidate,
            precedes,
        } => {
            if !first.live(first.organization) || !candidate.live(first.organization) {
                return InvalidCursor;
            }
            NextCase {
                first: Some(if precedes { candidate } else { first }),
            }
        }
        I::Activity {
            through,
            latest,
            row,
        } => match row {
            Some(row) if row.world_tick <= through => ReadClock {
                latest,
                source: row.source,
                tick: row.world_tick,
            },
            Some(_) => NextActivity { latest },
            None => CheckWindow { latest },
        },
        I::Clock {
            latest,
            source,
            clock,
            covered,
        } => {
            let replace = covered && latest.is_none_or(|best| clock >= best.clock);
            if replace {
                NextActivity {
                    latest: Some(Activity { clock, source }),
                }
            } else {
                NextActivity { latest }
            }
        }
        I::Trigger { window, latest } => match window {
            Window::Skip => Skip,
            Window::OpenDormancy => Propose {
                trigger: latest.map(|row| row.source),
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::Input::{Clock, Compare, Trigger, Visit};
    use super::{Activity, Case, Decision::*, Input, Lane::*, Phase::*, Receipt, Window, decide};

    const LIVE: Case = Case {
        key: 7,
        organization: 2,
        dormancy: false,
        phase: Protected,
    };
    const BEST: Option<Activity> = Some(Activity {
        clock: 5,
        source: 9,
    });

    #[test]
    fn hot_stops_at_first_active_even_if_no_command_due() {
        let visit = |row| {
            decide(Visit {
                lane: Hot,
                organization: 2,
                first: None,
                row: Some(row),
            })
        };
        for phase in [Resolved, Cancelled] {
            assert_eq!(visit(Case { phase, ..LIVE }), NextCase { first: None });
        }
        assert_eq!(visit(LIVE), CheckPhase { case: LIVE });
        let other = Case {
            organization: 4,
            ..LIVE
        };
        assert_eq!(visit(other), NextCase { first: None });
    }

    #[test]
    fn paged_uses_raw_keys_not_numeric_handles() {
        let later = Case { key: 1, ..LIVE };
        for precedes in [true, false] {
            let out = decide(Compare {
                first: later,
                candidate: LIVE,
                precedes,
            });
            assert_eq!(
                out,
                NextCase {
                    first: Some(if precedes { LIVE } else { later })
                }
            );
        }
    }

    #[test]
    fn vacancy_and_dormancy_require_evidence() {
        let case = Case {
            dormancy: true,
            ..LIVE
        };
        for first in [None, Some(case)] {
            let end = decide(Visit {
                lane: Paged,
                organization: 2,
                first,
                row: None,
            });
            assert_eq!(end, CheckEvidence { case: first });
        }
    }

    #[test]
    fn stale_cursor_is_not_a_vacancy() {
        for (lane, organization) in [(Hot, 2), (Paged, 3)] {
            let out = decide(Visit {
                lane,
                organization,
                first: Some(LIVE),
                row: None,
            });
            assert_eq!(out, InvalidCursor);
        }
    }

    #[test]
    fn watermark_is_inclusive_and_precedes_clock_lookup() {
        let step = |through| {
            decide(Input::Activity {
                through,
                latest: BEST,
                row: Some(Receipt {
                    source: 8,
                    world_tick: 12,
                }),
            })
        };
        assert_eq!(step(11), NextActivity { latest: BEST });
        assert_eq!(
            step(12),
            ReadClock {
                latest: BEST,
                source: 8,
                tick: 12
            }
        );
    }

    #[test]
    fn last_certified_tie_wins_regardless_of_reference_order() {
        let cases = [(4, true, false), (5, false, false), (5, true, true), (6, true, true)];
        for (clock, covered, wins) in cases {
            let out = decide(Clock {
                latest: BEST,
                clock,
                covered,
                source: 1,
            });
            let latest = if wins {
                Some(Activity { clock, source: 1 })
            } else {
                BEST
            };
            assert_eq!(out, NextActivity { latest });
        }
    }

    #[test]
    fn no_trigger_and_no_command_differ() {
        for latest in [None, BEST] {
            let submit = decide(Trigger {
                window: Window::OpenDormancy,
                latest,
            });
            assert_eq!(submit, Propose { trigger: latest.map(|a| a.source) });
            assert_eq!(decide(Trigger { window: Window::Skip, latest }), Skip);
        }
    }

    #[test]
    fn no_implicit_end_of_scan() {
        let incomplete = r#"{"kind":"visit","organization":2,"first":null,"lane":"hot"}"#;
        assert!(serde_json::from_str::<Input>(incomplete).is_err());
    }
}
