//! Run independently before organization.alliance_admission and again on
//! the resulting native event before publication. Never reuse the action
//! verdict. Bind each run to its admitted prefix, point and cursor. Use the
//! canonical alliance ID for actions and the raw one for events. Intern exact
//! bytes locally, never hashes. Host retains authorization and publication.
//!
//! Keep all native charges, including Paged qualification and initial visit.
//! Null ends a scan. Never translate a read or budget error into an end.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Path {
    Hot,
    Paged,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Point {
    Action,
    Event,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Subject {
    Join,
    Leave,
    Dissolve,
    Other,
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

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scan {
    HotActionRisk,
    Action,
    Event,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LegacyPhase {
    Active,
    Notice,
    Protected,
    Limited,
    Resolved,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
    None,
    Frozen,
    Obligations,
    Business,
    Residual,
    Complete,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Legacy {
    organization: Key,
    phase: LegacyPhase,
    disposition: Disposition,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Deposit {
    outer: Key,
    organization: Key,
    disposed: bool,
}

impl Deposit {
    fn pending(&self, id: Key) -> bool {
        self.organization == id && !self.disposed
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Stage {
    // Deposit uses asset_key. EstateDepositSource uses its supplied outer key.
    Source { deposit: Deposit },
    Custody { asset: Key, update_deposit: bool },
    Other {},
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Start {
        path: Path,
        point: Point,
        subject: Subject,
        has_rules: bool,
    },
    // Dissolution only. Use registration(id), including staged enables.
    Registration {
        point: Point,
        found: bool,
    },
    // Paged uses the native paid for_each_case visitor. Pass the effective
    // phase after the latest open and all later changes, including Close.
    Case {
        path: Path,
        point: Point,
        id: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Case>,
    },
    Legacy {
        scan: Scan,
        subject: Subject,
        id: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Legacy>,
    },
    Base {
        path: Path,
        id: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Deposit>,
    },
    Activity {
        id: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Stage>,
    },
    // Scan the entire prefix backwards for each pending candidate. On
    // NextBase or NextActivity resume the original forward cursor.
    Reverse {
        id: Key,
        outer: Key,
        base: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Stage>,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Clear,
    // Action rejection: organization_estate_requires_case_disposition.
    // Event preflight failure: organization_case_required.
    Protected,
    ReadRegistration,
    NextCase,
    NextLegacy { scan: Scan },
    NextBase,
    NextActivity,
    StartReverse { outer: Key, base: bool },
    PreviousStage,
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I, Path::*, Point::*};

    match input {
        I::Start {
            subject: Subject::Other,
            ..
        }
        | I::Start {
            path: Hot,
            has_rules: false,
            ..
        } => Clear,
        I::Start {
            point: Action,
            subject: Subject::Dissolve,
            ..
        } => ReadRegistration,
        I::Start { .. } => NextCase,
        I::Registration { found: true, .. } => Protected,
        I::Registration { point: Action, .. } => NextCase,
        I::Registration { point: Event, .. } => NextBase,
        I::Case {
            id, row: Some(c), ..
        } => {
            if c.organization == id && !matches!(c.phase, Phase::Resolved | Phase::Cancelled) {
                Protected
            } else {
                NextCase
            }
        }
        I::Case { path, point, .. } => NextLegacy {
            scan: match (path, point) {
                (Hot, Action) => Scan::HotActionRisk,
                (Paged, Action) => Scan::Action,
                (_, Event) => Scan::Event,
            },
        },
        I::Legacy {
            scan,
            id,
            row: Some(c),
            ..
        } => {
            if c.organization == id
                && !matches!(c.phase, LegacyPhase::Resolved)
                && (scan == Scan::Action
                    || !matches!(c.disposition, Disposition::None)
                    || matches!(c.phase, LegacyPhase::Protected | LegacyPhase::Limited))
            {
                Protected
            } else {
                NextLegacy { scan }
            }
        }
        // Hot's risk check precedes a second traversal of all old cases.
        I::Legacy {
            scan: Scan::HotActionRisk,
            ..
        } => NextLegacy { scan: Scan::Action },
        I::Legacy {
            scan,
            subject: Subject::Dissolve,
            ..
        } => match scan {
            Scan::Event => ReadRegistration,
            _ => NextBase,
        },
        I::Legacy { .. } => Clear,
        I::Base {
            path,
            id,
            row: Some(d),
        } => {
            if !d.pending(id) {
                NextBase
            } else if matches!(path, Hot) {
                Protected
            } else {
                StartReverse {
                    outer: d.outer,
                    base: true,
                }
            }
        }
        I::Base { path: Hot, .. } => Clear,
        I::Base { .. } => NextActivity,
        I::Activity { row: None, .. } => Clear,
        I::Activity {
            id,
            row: Some(Stage::Source { deposit }),
        } if deposit.pending(id) => StartReverse {
            outer: deposit.outer,
            base: false,
        },
        I::Activity { .. } => NextActivity,
        I::Reverse {
            id,
            outer,
            base,
            row,
        } => {
            let resume = if base { NextBase } else { NextActivity };
            match row {
                Some(Stage::Source { deposit }) if deposit.outer == outer => {
                    if deposit.pending(id) { Protected } else { resume }
                }
                Some(Stage::Custody {
                    asset,
                    update_deposit: true,
                }) if asset == outer => resume,
                Some(_) => PreviousStage,
                None if base => Protected,
                None => NextActivity,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Case, Decision::*, Deposit, Disposition as D, Input as I, Legacy, LegacyPhase as L, Path::*,
        Phase, Point::*, Scan, Stage, Subject::*, decide,
    };

    fn deposit(outer: u64, organization: u64, disposed: bool) -> Deposit {
        Deposit {
            outer,
            organization,
            disposed,
        }
    }

    #[test]
    fn registration_is_first_only_for_dissolution_actions() {
        let start = |path, point, subject, has_rules| {
            decide(I::Start {
                path,
                point,
                subject,
                has_rules,
            })
        };
        assert_eq!(start(Hot, Action, Dissolve, false), Clear);
        assert_eq!(start(Paged, Action, Dissolve, false), ReadRegistration);
        assert_eq!(start(Hot, Event, Dissolve, true), NextCase);
        assert_eq!(start(Paged, Action, Join, true), NextCase);
        assert_eq!(start(Paged, Event, Other, true), Clear);
    }

    #[test]
    fn only_current_open_cases_block() {
        let check = |organization, phase| {
            decide(I::Case {
                path: Paged,
                point: Event,
                id: 1,
                row: Some(Case { organization, phase }),
            })
        };
        assert_eq!(check(2, Phase::Protected), NextCase);
        assert_eq!(check(1, Phase::Cancelled), NextCase);
        assert_eq!(check(1, Phase::Resolved), NextCase);
        assert_eq!(check(1, Phase::AwaitingNotice), Protected);
    }

    #[test]
    fn hot_checks_risk_before_restarting_the_legacy_scan() {
        let end = |path| {
            decide(I::Case {
                path,
                point: Action,
                id: 1,
                row: None,
            })
        };
        let next = NextLegacy { scan: Scan::Action };
        assert_eq!(end(Hot), NextLegacy { scan: Scan::HotActionRisk });
        assert_eq!(end(Paged), next);
        let last = |scan, subject| {
            decide(I::Legacy {
                scan,
                subject,
                id: 1,
                row: None,
            })
        };
        assert_eq!(last(Scan::HotActionRisk, Leave), next);
        assert_eq!(last(Scan::Action, Leave), Clear);
        assert_eq!(last(Scan::Action, Dissolve), NextBase);
        assert_eq!(last(Scan::Event, Dissolve), ReadRegistration);
    }

    #[test]
    fn legacy_notice_and_disposition_distinguish_event_from_action() {
        let check = |scan, phase, disposition| {
            decide(I::Legacy {
                scan,
                subject: Join,
                id: 1,
                row: Some(Legacy {
                    organization: 1,
                    phase,
                    disposition,
                }),
            })
        };
        let next = NextLegacy { scan: Scan::Event };
        assert_eq!(check(Scan::Action, L::Notice, D::None), Protected);
        assert_eq!(check(Scan::Event, L::Notice, D::None), next);
        assert_eq!(check(Scan::Event, L::Active, D::Frozen), Protected);
        assert_eq!(check(Scan::Event, L::Limited, D::None), Protected);
        assert_eq!(check(Scan::Event, L::Resolved, D::Complete), next);
    }

    #[test]
    fn pending_base_rows_require_a_reverse_check_only_on_paged() {
        let base = |path, row| decide(I::Base { path, id: 1, row });
        let row = || Some(deposit(8, 1, false));
        assert_eq!(base(Hot, row()), Protected);
        assert_eq!(base(Paged, row()), StartReverse { outer: 8, base: true });
        assert_eq!(base(Paged, Some(deposit(8, 1, true))), NextBase);
        assert_eq!(base(Paged, None), NextActivity);
        assert_eq!(base(Hot, None), Clear);
    }

    #[test]
    fn only_effective_custody_of_the_same_asset_hides_a_deposit() {
        let step = |row| {
            decide(I::Reverse {
                id: 1,
                outer: 8,
                base: true,
                row,
            })
        };
        let custody = |asset, update_deposit| {
            Some(Stage::Custody {
                asset,
                update_deposit,
            })
        };
        assert_eq!(step(custody(8, false)), PreviousStage);
        assert_eq!(step(custody(9, true)), PreviousStage);
        assert_eq!(step(custody(8, true)), NextBase);
        assert_eq!(step(None), Protected);
    }

    #[test]
    fn latest_matching_source_uses_outer_key_even_if_organization_changes() {
        let source = |outer, organization| {
            Some(Stage::Source {
                deposit: deposit(outer, organization, false),
            })
        };
        let step = |row| {
            decide(I::Reverse {
                id: 1,
                outer: 8,
                base: false,
                row,
            })
        };
        let first = decide(I::Activity { id: 1, row: source(8, 1) });
        assert_eq!(first, StartReverse { outer: 8, base: false });
        assert_eq!(step(source(9, 1)), PreviousStage);
        assert_eq!(step(source(8, 2)), NextActivity);
        assert_eq!(step(source(8, 1)), Protected);
    }
}
