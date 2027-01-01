//! AdvancePhase after command authentication. Pin the case, registration,
//! actor, paid scan positions and staged prefix across all calls. Propagate
//! every control error. Use exact byte keys and, for source references,
//! order-preserving ranks shared by all activity rows (ties included).
//! Hashing, controller proofs, authorization, reservations and atomic writes
//! remain host obligations. A census suggestion never authorizes a transition.
use serde::{Deserialize, Serialize};

const PERIOD: u64 = 1440;
const PROTECTION: u64 = 30 * PERIOD;
const WINDOW: u64 = 7 * PERIOD;
const DRIFT: &str = "organization_case_manifest_drift";
const EVIDENCE: &str = "organization_activity_evidence_unavailable";

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Notice,
    Protection,
    CandidateCollection,
    Protected,
    Cancelled,
    Resolved,
    Other,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClockRow {
    certified: bool,
    world: u64,
    receipt: u64,
    writes: bool,
    notice: bool,
    remedy: bool,
    from: u64,
    through: u64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Missing {},
    Case {
        revision: u64,
        expected: u64,
        phase: Phase,
    },
    Registration {
        present: bool,
    },
    Manifest {
        computed: u64,
        registered: u64,
        frozen: u64,
        current_count: u64,
        frozen_count: u64,
        dormant: bool,
    },
    // Charge the length of the current reference before each comparison.
    Reference {
        current: u64,
        frozen: u64,
        remaining: u64,
        dormant: bool,
    },
    Watermark {
        started: bool,
        paused: bool,
        complete: u64,
        now: u64,
    },
    Catalogue {
        count: u64,
    },
    // Always prepay the role lookup and founder comparison.
    Actor {
        founder: u64,
        actor: u64,
        appointed: bool,
    },
    Controller {
        matches: bool,
    },
    Holder {
        matches: bool,
    },
    // For now and each receipt tick, fold base intervals then staged
    // appends. Unknown extensions do not add certified time.
    Interval {
        world: u64,
        receipt: u64,
        enabled: u64,
        tick: u64,
        row: ClockRow,
    },
    Clock {
        phase: Phase,
        revision: u64,
        clock: u64,
        opened: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        notified: Option<u64>,
        #[serde(deserialize_with = "Option::deserialize")]
        window: Option<u64>,
        #[serde(deserialize_with = "Option::deserialize")]
        end: Option<u64>,
    },
    // Re-read the watermark. Visit staged overrides of base rows, then
    // staged settlements including repeated keys. Never stop at first hit.
    Activity {
        tick: u64,
        complete: u64,
    },
    ActivityClock {
        covered: bool,
        clock: u64,
        after: u64,
        pair: (u64, u64),
        #[serde(deserialize_with = "Option::deserialize")]
        latest: Option<(u64, u64)>,
    },
    EndNotice {
        revision: u64,
        clock: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        notified: Option<u64>,
        #[serde(deserialize_with = "Option::deserialize")]
        latest: Option<(u64, u64)>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Denied { reason: &'static str },
    InvalidCursor,
    ReadRegistration,
    ReadManifest,
    CompareReference { remaining: u64 },
    ReadWatermark,
    ReadCatalogue,
    ReadActor,
    VerifyController,
    VerifyHolder,
    ReadClock,
    Contribution { ticks: u64, covered: bool },
    ScanActivity { after: u64 },
    ReadActivityClock,
    KeepLatest,
    ReplaceLatest,
    // Only a protection start overwrites existing window fields. Append
    // the selected resume receipt, if any, before the new stage receipt.
    Advance {
        phase: Phase,
        revision: u64,
        start: Option<u64>,
        window: Option<u64>,
        end: Option<u64>,
        resume: Option<u64>,
    },
}

fn references(remaining: u64, dormant: bool) -> Decision {
    if remaining != 0 {
        Decision::CompareReference { remaining }
    } else if dormant {
        Decision::ReadWatermark
    } else {
        Decision::ReadActor
    }
}

fn advance(phase: Phase, rev: u64, start: Option<u64>, resume: Option<u64>) -> Decision {
    Decision::Advance {
        phase,
        revision: rev.saturating_add(1),
        start,
        window: start.map(|t| t.saturating_add(PROTECTION - WINDOW)),
        end: start.map(|t| t.saturating_add(PROTECTION)),
        resume,
    }
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I, Phase::*};
    let deny = |reason| Denied { reason };
    match input {
        I::Missing {} => deny("organization_continuity_case_missing"),
        I::Case {
            revision,
            expected,
            phase,
        } => {
            if revision != expected || matches!(phase, Resolved | Cancelled) {
                deny("organization_continuity_case_stale_or_terminal")
            } else {
                ReadRegistration
            }
        }
        I::Registration { present: false } => deny("organization_registration_missing"),
        I::Registration { present: true } => ReadManifest,
        I::Manifest {
            computed,
            registered,
            frozen,
            current_count,
            frozen_count,
            dormant,
        } => {
            if computed != registered {
                deny("organization_manifest_drift")
            } else if registered != frozen || current_count != frozen_count {
                deny(DRIFT)
            } else {
                references(current_count, dormant)
            }
        }
        I::Reference {
            current,
            frozen,
            remaining,
            dormant,
        } => {
            if remaining == 0 {
                InvalidCursor
            } else if current != frozen {
                deny(DRIFT)
            } else {
                references(remaining - 1, dormant)
            }
        }
        I::Watermark {
            started: true,
            paused: false,
            complete,
            now,
        } if complete >= now => ReadCatalogue,
        I::Catalogue { count: 1.. } => ReadActor,
        I::Watermark { .. } | I::Catalogue { .. } => deny(EVIDENCE),
        I::Actor {
            founder,
            actor,
            appointed,
        } => {
            if founder == actor || appointed {
                VerifyController
            } else {
                VerifyHolder
            }
        }
        I::Controller { matches: false } => VerifyHolder,
        I::Controller { matches: true } | I::Holder { matches: true } => ReadClock,
        I::Holder { matches: false } => deny("organization_phase_advance_authority_required"),
        I::Interval {
            world,
            receipt,
            enabled,
            tick,
            row,
        } => {
            let eligible = row.certified
                && row.world == world
                && row.receipt == receipt
                && row.writes
                && row.notice
                && row.remedy
                && row.from <= tick;
            let ticks = if eligible && row.through >= enabled {
                let start = row.from.max(enabled.saturating_add(1));
                row.through.min(tick).saturating_sub(start).saturating_add(1)
            } else {
                0
            };
            Contribution {
                ticks,
                covered: eligible && row.through >= tick,
            }
        }
        I::Clock {
            phase,
            revision,
            clock,
            opened,
            notified,
            window,
            end,
        } => match phase {
            Notice => ScanActivity {
                after: notified.unwrap_or(opened),
            },
            Protection if window.is_some_and(|t| clock >= t) => {
                advance(CandidateCollection, revision, None, None)
            }
            Protection => deny("organization_protection_window_pending"),
            CandidateCollection if end.is_some_and(|t| clock >= t) => {
                advance(Protected, revision, None, None)
            }
            CandidateCollection => deny("organization_candidate_window_pending"),
            _ => deny("organization_phase_not_advanceable"),
        },
        I::Activity { tick, complete } if tick <= complete => ReadActivityClock,
        I::Activity { .. } => KeepLatest,
        I::ActivityClock {
            covered,
            clock,
            after,
            pair,
            latest,
        } => {
            if covered && clock > after && latest.is_none_or(|prior| pair >= prior) {
                ReplaceLatest
            } else {
                KeepLatest
            }
        }
        I::EndNotice {
            revision,
            clock,
            notified,
            latest,
        } => {
            if let Some((_, receipt)) = latest {
                advance(Cancelled, revision, None, Some(receipt))
            } else if clock >= notified.unwrap_or(clock).saturating_add(7 * PERIOD) {
                advance(Protection, revision, Some(clock), None)
            } else {
                deny("organization_notice_window_pending")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input as I, Phase::*, *};

    #[test]
    fn stale_or_terminal_stops_before_registration() {
        for phase in [Cancelled, Resolved, Notice] {
            let result = decide(I::Case {
                revision: 2,
                expected: if phase == Notice { 1 } else { 2 },
                phase,
            });
            assert_eq!(
                result,
                Denied {
                    reason: "organization_continuity_case_stale_or_terminal"
                }
            );
        }
    }

    #[test]
    fn manifest_precedes_evidence_and_distinguishes_drift() {
        let manifest = |computed, frozen| {
            decide(I::Manifest {
                computed,
                registered: 5,
                frozen,
                current_count: 1,
                frozen_count: 1,
                dormant: true,
            })
        };
        assert_eq!(
            manifest(4, 3),
            Denied {
                reason: "organization_manifest_drift"
            }
        );
        assert_eq!(manifest(5, 3), Denied { reason: DRIFT });
        assert_eq!(manifest(5, 5), CompareReference { remaining: 1 });
        let last = |dormant| {
            decide(I::Reference {
                current: 9,
                frozen: 9,
                remaining: 1,
                dormant,
            })
        };
        assert_eq!(last(true), ReadWatermark);
        assert_eq!(last(false), ReadActor);
    }

    #[test]
    fn only_complete_watermark_reaches_catalogue() {
        let watermark = |complete| {
            decide(I::Watermark {
                started: true,
                paused: false,
                complete,
                now: 7,
            })
        };
        assert_eq!(watermark(6), Denied { reason: EVIDENCE });
        assert_eq!(watermark(7), ReadCatalogue);
        assert_eq!(decide(I::Catalogue { count: 0 }), Denied { reason: EVIDENCE });
        assert_eq!(decide(I::Catalogue { count: 1 }), ReadActor);
    }

    #[test]
    fn appointment_requires_binding_and_preserves_holder_fallback() {
        let actor = |appointed| {
            decide(I::Actor {
                founder: 1,
                actor: 2,
                appointed,
            })
        };
        assert_eq!(actor(true), VerifyController);
        assert_eq!(actor(false), VerifyHolder);
        assert_eq!(decide(I::Controller { matches: false }), VerifyHolder);
        assert_eq!(decide(I::Controller { matches: true }), ReadClock);
        assert_eq!(decide(I::Holder { matches: true }), ReadClock);
        assert!(matches!(decide(I::Holder { matches: false }), Denied { .. }));
    }

    #[test]
    fn certified_ticks_and_coverage_are_independent() {
        let interval = |tick, receipt| {
            decide(I::Interval {
                world: 2,
                receipt: 3,
                enabled: 4,
                tick,
                row: ClockRow {
                    certified: true,
                    world: 2,
                    receipt,
                    writes: true,
                    notice: true,
                    remedy: true,
                    from: 1,
                    through: 9,
                },
            })
        };
        assert_eq!(interval(7, 3), Contribution { ticks: 3, covered: true });
        assert_eq!(interval(10, 3), Contribution { ticks: 5, covered: false });
        assert_eq!(interval(7, 2), Contribution { ticks: 0, covered: false });
    }

    fn clock(phase: Phase, clock: u64) -> Decision {
        decide(I::Clock {
            phase,
            revision: 2,
            clock,
            opened: 10,
            notified: None,
            window: Some(14),
            end: Some(18),
        })
    }

    #[test]
    fn latest_requires_a_strictly_later_certified_time_and_uses_bytes_for_ties() {
        assert_eq!(clock(Notice, 50), ScanActivity { after: 10 });
        assert_eq!(decide(I::Activity { tick: 8, complete: 7 }), KeepLatest);
        let select = |covered, clock, pair| {
            decide(I::ActivityClock {
                covered,
                clock,
                after: 10,
                pair,
                latest: Some((7, 2)),
            })
        };
        assert_eq!(select(false, 11, (9, 2)), KeepLatest);
        assert_eq!(select(true, 10, (9, 2)), KeepLatest);
        assert_eq!(select(true, 11, (7, 1)), KeepLatest);
        assert_eq!(select(true, 11, (7, 2)), ReplaceLatest);
        assert_eq!(select(true, 11, (7, 3)), ReplaceLatest);
    }

    #[test]
    fn activity_cancels_even_at_the_deadline() {
        let end = |clock, latest| {
            decide(I::EndNotice {
                revision: 8,
                clock,
                notified: Some(1),
                latest,
            })
        };
        assert!(matches!(end(10_080, None), Denied { .. }));
        assert_eq!(end(10_081, Some((8, 6))), advance(Cancelled, 8, None, Some(6)));
        assert_eq!(
            end(10_081, None),
            Advance {
                phase: Protection,
                revision: 9,
                start: Some(10_081),
                window: Some(43_201),
                end: Some(53_281),
                resume: None,
            }
        );
    }

    #[test]
    fn later_windows_are_inclusive_and_do_not_reset_protection() {
        assert!(matches!(clock(Protection, 13), Denied { .. }));
        assert_eq!(clock(Protection, 14), advance(CandidateCollection, 2, None, None));
        assert!(matches!(clock(CandidateCollection, 17), Denied { .. }));
        assert_eq!(clock(CandidateCollection, 18), advance(Protected, 2, None, None));
        assert!(matches!(clock(Protected, 99), Denied { .. }));
    }

    #[test]
    fn missing_notice_uses_current_clock_and_saturates() {
        let end = |clock| {
            decide(I::EndNotice {
                revision: u64::MAX,
                clock,
                notified: None,
                latest: None,
            })
        };
        assert!(matches!(end(99), Denied { .. }));
        assert_eq!(
            end(u64::MAX),
            Advance {
                phase: Protection,
                revision: u64::MAX,
                start: Some(u64::MAX),
                window: Some(u64::MAX),
                end: Some(u64::MAX),
                resume: None,
            }
        );
    }
}
