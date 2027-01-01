//! Only OpenDormancyCase and OpenVoluntaryCase after replay, world binding,
//! controller and system preflight. Never route the eight retired commands.
//! Bind each continuation to the same command, admitted prefix, clock and
//! paid cursor. Keys intern exact raw bytes with inverse mappings, not order.
//! The host verifies authority, proofs and governance independently. Meter
//! every native visit, keep original reservations, propagate failures and
//! install only the fully funded atomic change. Null never means read error.
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

type Key = u64;
const EVIDENCE: &str = "organization_activity_evidence_unavailable";
const FOUNDER: &str = "organization_founder_or_charter_confirmation_required";
const HOLDER: &str = "organization_case_open_authority_required";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Dormancy,
    VoluntaryDissolution,
    VoluntaryReorganization,
}

#[derive(Deserialize)]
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Case {
    organization: Key,
    phase: Phase,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Interval {
    certified: bool,
    binding: Key,
    receipt: Key,
    writes: bool,
    notice: bool,
    remedy: bool,
    from: u64,
    through: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Window {
    OpenDormancy,
    Skip,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Opening {
    now: u64,
    clock: u64,
    #[serde(deserialize_with = "Option::deserialize")]
    trigger: Option<Key>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Registration {
        origin: Origin,
        found: bool,
    },
    // Effective watermark, including staged registrations, closes and pauses.
    Watermark {
        started: bool,
        paused: bool,
        complete_through: u64,
        now: u64,
    },
    Catalogue {
        count: u64,
    },
    // Hash the two-pass manifest for the embedded registration organization.
    // Use retained world rules on Hot and the paid view on Paged. Read the
    // latest staged root and references by REQUESTED organization afterwards.
    Manifest {
        origin: Origin,
        computed: Key,
        current: Key,
    },
    // Iterate the native paid for_each_case view, including staged opens,
    // phase changes and cancellations. Null is the end of this scan.
    Case {
        origin: Origin,
        organization: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Case>,
    },
    ExpectedRoot {
        current: Key,
        expected: Key,
    },
    // Re-read the watermark. Walk base receipts with newest overrides,
    // then every matching staged settlement with its latest row. Charge
    // source length before the watermark filter. No notice cutoff applies.
    Activity {
        complete_through: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        latest_tick: Option<u64>,
        #[serde(deserialize_with = "Option::deserialize")]
        candidate_tick: Option<u64>,
    },
    // Compare equal-offset raw byte blocks, never equality keys. Use
    // equal widths except for the last block, including any unmatched tail.
    SourceBlock {
        candidate: Vec<u8>,
        latest: Vec<u8>,
        last: bool,
    },
    Trigger {
        #[serde(deserialize_with = "Option::deserialize")]
        actual: Option<Key>,
        #[serde(deserialize_with = "Option::deserialize")]
        expected: Option<Key>,
    },
    // Each clock starts at (0, false). Visit all base intervals, then
    // staged appends for this organization. Unknown extensions add nothing.
    // Charge the binding and receipt even when the interval is ineligible.
    Interval {
        enabled: u64,
        binding: Key,
        receipt: Key,
        tick: u64,
        total: u64,
        covered: bool,
        row: Interval,
    },
    // The current clock's coverage flag does not gate either command.
    CurrentClock {
        origin: Origin,
        now: u64,
        clock: u64,
    },
    BaselineWatermark {
        #[serde(deserialize_with = "Option::deserialize")]
        started: Option<u64>,
    },
    BaselineClock {
        clock: u64,
        baseline: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        latest_tick: Option<u64>,
    },
    ActivityClock {
        clock: u64,
        baseline: u64,
        latest: u64,
        covered: bool,
    },
    // Feed only organization.continuity's Dormancy response for this
    // exact CheckDormancy. No census result or earlier clock is reusable.
    Window {
        result: Window,
    },
    // Re-read registration. Nonfounders use the authenticated member_matches
    // probe (retained alliance, staged enable or open history, member binding).
    Holder {
        actor: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        founder: Option<Key>,
    },
    Member {
        confirmed: bool,
        opening: Opening,
    },
    // Founder path uses the latest alliance and prepays its full roster.
    FounderAlliance {
        found: bool,
    },
    FounderMember {
        actor: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        member: Option<Key>,
        opening: Opening,
    },
    Charter {
        current: Key,
        expected: Key,
    },
    // The host resolves the current registration controller and binding.
    Controller {
        origin: Origin,
        confirmed: bool,
    },
    // Voluntary uses latest formed_by, not a membership test.
    VoluntaryFounder {
        actor: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        formed_by: Option<Key>,
    },
    ApprovalVerified {},
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidStep,
    Denied { reason: &'static str },
    ReadWatermark,
    ReadCatalogue,
    ReadManifest,
    NextCase,
    CheckExpectedRoot,
    ReadActivityWatermark,
    NextActivity,
    ReplaceLatest,
    CompareSource,
    CheckTrigger,
    ReadCurrentClock,
    NextInterval { total: u64, covered: bool },
    ClockOverflow { wrapped: u64, covered: bool },
    ReadBaselineWatermark,
    ReadBaselineClock { tick: u64 },
    ReadActivityClock { tick: u64 },
    CheckDormancy {
        clock: u64,
        observation_start: u64,
        latest_activity: Option<u64>,
    },
    ReadHolderRegistration,
    VerifyMember,
    VerifyController,
    ReadFounderAlliance,
    NextFounderMember,
    CheckCharter,
    ReadVoluntaryFounder,
    CheckApproval,
    // Request key becomes case ID, first stage receipt and result. Pin
    // registration receipt and full latest manifest including its refs.
    // All later lifecycle fields are empty. Keep the trigger even if its
    // activity tick did not contribute to the inactivity clock.
    PrepareOpen {
        origin: Origin,
        policy_version: u32,
        revision: u64,
        phase: &'static str,
        disposition: &'static str,
        opened_at_world_tick: u64,
        opened_at_clock: u64,
        trigger: Option<Key>,
    },
}

fn deny(reason: &'static str) -> Decision {
    Decision::Denied { reason }
}

fn prepare(origin: Origin, opening: Opening) -> Decision {
    Decision::PrepareOpen {
        origin,
        policy_version: 1,
        revision: 1,
        phase: "awaiting_notice",
        disposition: "none",
        opened_at_world_tick: opening.now,
        opened_at_clock: opening.clock,
        trigger: opening.trigger,
    }
}

fn interval(
    enabled: u64,
    binding: Key,
    receipt: Key,
    tick: u64,
    total: u64,
    covered: bool,
    row: Interval,
) -> Decision {
    use self::Decision::*;
    let eligible = row.certified
        && row.binding == binding
        && row.receipt == receipt
        && row.writes
        && row.notice
        && row.remedy;
    let covered = covered || eligible && row.from <= tick && tick <= row.through;
    if !eligible || row.from > tick || row.through < enabled {
        return NextInterval { total, covered };
    }
    let start = row.from.max(enabled.saturating_add(1));
    // Native order is significant even when the clipped end precedes start.
    let contribution = row.through.min(tick).saturating_sub(start).saturating_add(1);
    match total.checked_add(contribution) {
        Some(total) => NextInterval { total, covered },
        // Native += follows the host build's overflow-check setting.
        None => ClockOverflow {
            wrapped: total.wrapping_add(contribution),
            covered,
        },
    }
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I, Origin::Dormancy};

    match input {
        I::Registration { found: false, .. } => deny("organization_continuity_not_enabled"),
        I::Registration {
            origin: Dormancy, ..
        } => ReadWatermark,
        I::Registration { .. } => ReadManifest,
        I::Watermark {
            started: true,
            paused: false,
            complete_through,
            now,
        } if complete_through >= now => ReadCatalogue,
        I::Watermark { .. } | I::Catalogue { count: 0 } => deny(EVIDENCE),
        I::Catalogue { .. } => ReadManifest,
        I::Manifest {
            computed, current, ..
        } if computed != current => deny("organization_manifest_drift"),
        I::Manifest {
            origin: Dormancy, ..
        } => NextCase,
        I::Manifest { .. } => CheckCharter,
        I::Case {
            organization,
            row: Some(row),
            ..
        } => {
            if row.organization == organization
                && !matches!(row.phase, Phase::Resolved | Phase::Cancelled)
            {
                deny("organization_continuity_case_already_open")
            } else {
                NextCase
            }
        }
        I::Case {
            origin: Dormancy, ..
        } => CheckExpectedRoot,
        I::Case { .. } => CheckApproval,
        I::ExpectedRoot { current, expected } if current != expected => {
            deny("organization_manifest_root_stale")
        }
        I::ExpectedRoot { .. } => ReadActivityWatermark,
        I::Activity {
            candidate_tick: None,
            ..
        } => CheckTrigger,
        I::Activity {
            complete_through,
            latest_tick,
            candidate_tick: Some(tick),
        } => {
            if tick > complete_through || latest_tick.is_some_and(|old| old > tick) {
                NextActivity
            } else if latest_tick == Some(tick) {
                CompareSource
            } else {
                ReplaceLatest
            }
        }
        I::SourceBlock {
            candidate,
            latest,
            last,
        } => {
            if !last && (candidate.is_empty() || candidate.len() != latest.len()) {
                return InvalidStep;
            }
            match candidate.cmp(&latest) {
                Ordering::Less => NextActivity,
                Ordering::Equal if !last => CompareSource,
                _ => ReplaceLatest,
            }
        }
        I::Trigger { actual, expected } if actual != expected => {
            deny("organization_activity_trigger_stale")
        }
        I::Trigger { .. } | I::ApprovalVerified {} => ReadCurrentClock,
        I::Interval {
            enabled,
            binding,
            receipt,
            tick,
            total,
            covered,
            row,
        } => interval(enabled, binding, receipt, tick, total, covered, row),
        I::CurrentClock {
            origin: Dormancy, ..
        } => ReadBaselineWatermark,
        I::CurrentClock { origin, now, clock } => prepare(
            origin,
            Opening {
                now,
                clock,
                trigger: None,
            },
        ),
        I::BaselineWatermark { started: Some(tick) } => ReadBaselineClock { tick },
        I::BaselineWatermark { started: None } => {
            deny("organization_activity_baseline_unavailable")
        }
        I::BaselineClock {
            latest_tick: Some(tick),
            ..
        } => ReadActivityClock { tick },
        I::BaselineClock {
            clock, baseline, ..
        } => CheckDormancy {
            clock,
            observation_start: baseline,
            latest_activity: None,
        },
        I::ActivityClock {
            clock,
            baseline,
            latest,
            covered,
        } => CheckDormancy {
            clock,
            observation_start: baseline,
            latest_activity: covered.then_some(latest),
        },
        I::Window { result: Window::Skip } => deny("organization_inactivity_window_pending"),
        I::Window {
            result: Window::OpenDormancy,
        } => ReadHolderRegistration,
        I::Holder { founder: None, .. } => deny(HOLDER),
        I::Holder {
            actor,
            founder: Some(founder),
        } if actor == founder => VerifyController,
        I::Holder { .. } => VerifyMember,
        I::Member {
            confirmed: true,
            opening,
        } => prepare(Dormancy, opening),
        I::Member { .. } => deny(HOLDER),
        I::FounderAlliance { found: true } => NextFounderMember,
        I::FounderAlliance { found: false } => deny(HOLDER),
        I::FounderMember {
            actor,
            member: Some(member),
            opening,
        } => {
            if member == actor {
                prepare(Dormancy, opening)
            } else {
                NextFounderMember
            }
        }
        I::FounderMember { .. } => deny(HOLDER),
        I::Charter { current, expected } if current != expected => deny(FOUNDER),
        I::Charter { .. } => VerifyController,
        I::Controller {
            origin: Dormancy,
            confirmed,
        } => {
            if confirmed {
                ReadFounderAlliance
            } else {
                deny(HOLDER)
            }
        }
        I::Controller { confirmed: true, .. } => ReadVoluntaryFounder,
        I::Controller { .. } => deny(FOUNDER),
        I::VoluntaryFounder { actor, formed_by } if formed_by == Some(actor) => NextCase,
        I::VoluntaryFounder { .. } => deny(FOUNDER),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Case, Decision::*, EVIDENCE, FOUNDER, HOLDER, Input as I, Interval, Opening, Origin::*,
        Phase, Window, decide, deny,
    };

    #[test]
    fn only_dormancy_requires_watermark_then_nonempty_catalogue() {
        let read = |origin, found| decide(I::Registration { origin, found });
        assert_eq!(read(Dormancy, false), deny("organization_continuity_not_enabled"));
        assert_eq!(read(VoluntaryDissolution, true), ReadManifest);
        assert_eq!(read(Dormancy, true), ReadWatermark);
        let watermark = |started, paused, complete_through| {
            decide(I::Watermark {
                started,
                paused,
                complete_through,
                now: 9,
            })
        };
        assert_eq!(watermark(false, false, 9), deny(EVIDENCE));
        assert_eq!(watermark(true, true, 9), deny(EVIDENCE));
        assert_eq!(watermark(true, false, 8), deny(EVIDENCE));
        assert_eq!(watermark(true, false, 9), ReadCatalogue);
        assert_eq!(decide(I::Catalogue { count: 0 }), deny(EVIDENCE));
        assert_eq!(decide(I::Catalogue { count: 1 }), ReadManifest);
    }

    #[test]
    fn manifest_drift_precedes_open_case_then_request_root() {
        let root = |origin, computed| {
            decide(I::Manifest {
                origin,
                current: 7,
                computed,
            })
        };
        assert_eq!(root(Dormancy, 8), deny("organization_manifest_drift"));
        assert_eq!(root(Dormancy, 7), NextCase);
        assert_eq!(root(VoluntaryReorganization, 7), CheckCharter);
        let check = |origin, row| {
            decide(I::Case {
                origin,
                organization: 4,
                row,
            })
        };
        let row = |phase| Some(Case { organization: 4, phase });
        assert_eq!(check(Dormancy, row(Phase::Cancelled)), NextCase);
        assert_eq!(
            check(Dormancy, row(Phase::Notice)),
            deny("organization_continuity_case_already_open")
        );
        assert_eq!(check(Dormancy, None), CheckExpectedRoot);
        assert_eq!(check(VoluntaryDissolution, None), CheckApproval);
        let expected = |expected| decide(I::ExpectedRoot { current: 7, expected });
        assert_eq!(expected(6), deny("organization_manifest_root_stale"));
        assert_eq!(expected(7), ReadActivityWatermark);
    }

    #[test]
    fn effective_receipt_cutoff_and_raw_ties_include_equal_replacements() {
        let tick = |candidate_tick| {
            decide(I::Activity {
                complete_through: 12,
                latest_tick: Some(11),
                candidate_tick,
            })
        };
        assert_eq!(tick(Some(13)), NextActivity);
        assert_eq!(tick(Some(12)), ReplaceLatest);
        assert_eq!(tick(Some(11)), CompareSource);
        assert_eq!(tick(Some(10)), NextActivity);
        assert_eq!(tick(None), CheckTrigger);
        let cmp = |candidate: &[u8], latest: &[u8], last| {
            decide(I::SourceBlock {
                candidate: candidate.to_vec(),
                latest: latest.to_vec(),
                last,
            })
        };
        assert_eq!(cmp(b"x", b"x", false), CompareSource);
        assert_eq!(cmp(b"x", b"x", true), ReplaceLatest);
        assert_eq!(cmp(b"xy", b"x", true), ReplaceLatest);
        assert_eq!(cmp(b"X", b"x", true), NextActivity);
        assert_eq!(cmp(b"", b"x", false), InvalidStep);
    }

    fn interval() -> Interval {
        Interval {
            certified: true,
            binding: 1,
            receipt: 2,
            writes: true,
            notice: true,
            remedy: true,
            from: 5,
            through: 14,
        }
    }

    #[test]
    fn clock_requires_certified_channels_and_registration_binding() {
        let check = |row| {
            decide(I::Interval {
                enabled: 6,
                binding: 1,
                receipt: 2,
                tick: 10,
                total: 3,
                covered: false,
                row,
            })
        };
        let missing = NextInterval {
            total: 3,
            covered: false,
        };
        let mut row = interval();
        row.remedy = false;
        assert_eq!(check(row), missing);
        let mut row = interval();
        row.receipt = 3;
        assert_eq!(check(row), missing);
        let mut row = interval();
        row.certified = false;
        assert_eq!(check(row), missing);
        assert_eq!(
            check(interval()),
            NextInterval {
                total: 7,
                covered: true,
            }
        );
    }

    #[test]
    fn clock_preserves_inclusive_saturating_operation_order() {
        let check = |total| {
            decide(I::Interval {
                enabled: 6,
                binding: 1,
                receipt: 2,
                tick: 6,
                total,
                covered: false,
                row: interval(),
            })
        };
        assert_eq!(
            check(0),
            NextInterval {
                total: 1,
                covered: true,
            }
        );
        assert_eq!(
            check(u64::MAX),
            ClockOverflow {
                wrapped: 0,
                covered: true,
            }
        );
    }

    #[test]
    fn trigger_comparison_precedes_baseline_and_latest_clocks() {
        let trigger = |actual| {
            decide(I::Trigger {
                actual,
                expected: Some(7),
            })
        };
        assert_eq!(trigger(None), deny("organization_activity_trigger_stale"));
        assert_eq!(trigger(Some(7)), ReadCurrentClock);
        assert_eq!(
            decide(I::CurrentClock {
                origin: Dormancy,
                now: 50_000,
                clock: 43_200,
            }),
            ReadBaselineWatermark
        );
        assert_eq!(
            decide(I::BaselineWatermark { started: None }),
            deny("organization_activity_baseline_unavailable")
        );
        let baseline = |latest_tick| {
            decide(I::BaselineClock {
                clock: 43_200,
                baseline: 0,
                latest_tick,
            })
        };
        assert_eq!(baseline(Some(5)), ReadActivityClock { tick: 5 });
        assert_eq!(
            baseline(None),
            CheckDormancy {
                clock: 43_200,
                observation_start: 0,
                latest_activity: None,
            }
        );
    }

    fn opening() -> Opening {
        Opening {
            now: 50_000,
            clock: 43_200,
            trigger: Some(7),
        }
    }

    #[test]
    fn uncovered_activity_retains_the_trigger_but_cannot_delay_dormancy() {
        let latest = |covered| {
            decide(I::ActivityClock {
                clock: 43_200,
                baseline: 0,
                latest: 15,
                covered,
            })
        };
        assert!(matches!(
            latest(true),
            CheckDormancy {
                latest_activity: Some(15),
                ..
            }
        ));
        assert!(matches!(
            latest(false),
            CheckDormancy {
                latest_activity: None,
                ..
            }
        ));
        let window = |result| decide(I::Window { result });
        assert_eq!(window(Window::Skip), deny("organization_inactivity_window_pending"));
        assert_eq!(window(Window::OpenDormancy), ReadHolderRegistration);
        let member = |confirmed| decide(I::Member { confirmed, opening: opening() });
        assert_eq!(member(false), deny(HOLDER));
        assert!(matches!(
            member(true),
            PrepareOpen {
                origin: Dormancy,
                trigger: Some(7),
                opened_at_world_tick: 50_000,
                opened_at_clock: 43_200,
                ..
            }
        ));
    }

    #[test]
    fn dormant_founder_needs_both_controller_and_current_membership() {
        let check = |founder| decide(I::Holder { actor: 1, founder });
        assert_eq!(check(None), deny(HOLDER));
        assert_eq!(check(Some(2)), VerifyMember);
        assert_eq!(check(Some(1)), VerifyController);
        let controller = |confirmed| {
            decide(I::Controller {
                origin: Dormancy,
                confirmed,
            })
        };
        assert_eq!(controller(false), deny(HOLDER));
        assert_eq!(controller(true), ReadFounderAlliance);
        let read = |member| {
            decide(I::FounderMember {
                actor: 1,
                member,
                opening: opening(),
            })
        };
        assert_eq!(read(Some(2)), NextFounderMember);
        assert_eq!(read(None), deny(HOLDER));
        assert!(matches!(read(Some(1)), PrepareOpen { .. }));
    }

    #[test]
    fn voluntary_requires_charter_controller_founder_then_governance() {
        let charter = |expected| decide(I::Charter { current: 1, expected });
        assert_eq!(charter(2), deny(FOUNDER));
        assert_eq!(charter(1), VerifyController);
        for origin in [VoluntaryDissolution, VoluntaryReorganization] {
            let controller = |confirmed| decide(I::Controller { origin, confirmed });
            assert_eq!(controller(false), deny(FOUNDER));
            assert_eq!(controller(true), ReadVoluntaryFounder);
            let founder = |formed_by| decide(I::VoluntaryFounder { actor: 1, formed_by });
            assert_eq!(founder(None), deny(FOUNDER));
            assert_eq!(founder(Some(1)), NextCase);
            assert_eq!(decide(I::ApprovalVerified {}), ReadCurrentClock);
            assert_eq!(
                decide(I::CurrentClock {
                    origin,
                    now: 5,
                    clock: 0,
                }),
                PrepareOpen {
                    origin,
                    policy_version: 1,
                    revision: 1,
                    phase: "awaiting_notice",
                    disposition: "none",
                    opened_at_world_tick: 5,
                    opened_at_clock: 0,
                    trigger: None,
                }
            );
        }
    }
}
