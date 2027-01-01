//! Authorize, emergency_active and the read-only validity projection.
//! Bind calls to one paid snapshot and verbatim typed equality keys. Before
//! Authorize, verify the supplied evidence (shortage required) and current
//! sources. For matching recovery candidates use emergency.supply_evidence
//! without requiring shortage. Only its valid recovered result blocks.
//! Physical read, VM and budget errors must abort, never become InvalidRow.
//! The host retains identity, source verification, electricity debit and
//! atomic publication. A read result is never execution authority.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Route {
    Authorize,
    Execute,
    Read,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Observation {
    InvalidRow,
    NotRecovered,
    Recovered,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    region: Key,
    lineage: Key,
    #[serde(deserialize_with = "Option::deserialize")]
    last_start: Option<u64>,
}

impl Evidence {
    fn end(&self) -> Option<u64> {
        self.last_start?.checked_add(60)
    }

    fn fresh(&self, now: u64) -> bool {
        self.end().is_some_and(|end| end <= now && now - end <= 60)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Service {
    beneficiary: Key,
    region: Key,
    controller: Key,
    registered: u64,
}

impl Service {
    fn eligible(&self, party: Key, first: u64) -> bool {
        self.beneficiary == party && self.registered.checked_add(600).is_some_and(|t| t <= first)
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Execute {
        evidence_present: bool,
        overflowed: bool,
        active: bool,
        starts: u64,
        expires: u64,
        now: u64,
    },
    Read {
        active: bool,
        starts: u64,
        expires: u64,
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        evidence: Option<Evidence>,
    },
    Candidate { evidence: Evidence, candidate: Evidence },
    Observed { result: Observation },
    EndScan { route: Route },
    AfterSources { evidence: Evidence, now: u64 },
    Window { starts: u64, expires: u64, now: u64, quantity: i64 },
    Region { active: bool, expires: u64, region: Key, requested: Key, now: u64 },
    Provider {
        actor: Key,
        region: Key,
        first: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Service>,
    },
    Reviewer {
        reviewer: Key,
        provider_controller: Key,
        first: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Service>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidEvidence,
    BatchOverflow,
    Inactive,
    ScanEvidence,
    ValidateObservations,
    NextEvidence,
    CheckSources,
    EvidenceStale,
    Active,
    ReadValid,
    CheckWindow,
    NumericOverflow,
    WindowClosed,
    ScanRegion,
    RegionConflict,
    NextRegion,
    SourceUnverifiable,
    NextProvider,
    FindReviewer { controller: Key },
    NextReviewer,
    MissingAuthority,
    DebitElectricity { reviewer_controller: Key },
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Execute { evidence_present: false, .. } => InvalidEvidence,
        Input::Execute { overflowed: true, .. } => BatchOverflow,
        Input::Execute { active, starts, expires, now, .. } => {
            if active && starts <= now && now < expires { ScanEvidence } else { Inactive }
        }
        Input::Read { active, starts, expires, now, evidence } => {
            if active && starts <= now && now < expires && evidence.is_some_and(|e| e.fresh(now)) {
                ScanEvidence
            } else {
                Inactive
            }
        }
        Input::Candidate { evidence, candidate } => {
            if candidate.region == evidence.region && candidate.lineage == evidence.lineage
                && candidate.end() >= evidence.end()
            {
                ValidateObservations
            } else {
                NextEvidence
            }
        }
        Input::Observed { result: Observation::Recovered } => Inactive,
        Input::Observed { .. } => NextEvidence,
        Input::EndScan { route: Route::Authorize } => CheckWindow,
        Input::EndScan { route: Route::Execute } => CheckSources,
        Input::EndScan { route: Route::Read } => ReadValid,
        Input::AfterSources { evidence, now } => {
            if evidence.fresh(now) { Active } else { EvidenceStale }
        }
        Input::Window { starts, expires, now, quantity } => {
            if starts < now || starts % 60 != 0 {
                return WindowClosed;
            }
            let Some(lower) = starts.checked_add(60) else { return NumericOverflow };
            if expires <= lower {
                return WindowClosed;
            }
            let Some(upper) = starts.checked_add(600) else { return NumericOverflow };
            if expires > upper || quantity <= 0 { WindowClosed } else { ScanRegion }
        }
        Input::Region { active, expires, region, requested, now } => {
            if active && expires > now && region == requested { RegionConflict } else { NextRegion }
        }
        Input::Provider { actor, region, first, row } => match row {
            None => SourceUnverifiable,
            Some(s) if s.region == region && s.eligible(actor, first) => {
                FindReviewer { controller: s.controller }
            }
            Some(_) => NextProvider,
        },
        // First eligible reviewer across all regions. A controller collision
        // rejects immediately, not a request to search for another reviewer.
        Input::Reviewer { reviewer, provider_controller, first, row } => match row {
            None => MissingAuthority,
            Some(s) if !s.eligible(reviewer, first) => NextReviewer,
            Some(s) if s.controller == provider_controller => MissingAuthority,
            Some(s) => DebitElectricity { reviewer_controller: s.controller },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Evidence, Input::*, Observation, Route, Service, decide};

    fn evidence(last_start: Option<u64>) -> Evidence {
        Evidence { region: 3, lineage: 5, last_start }
    }

    #[test]
    fn activity_errors_and_half_open_interval() {
        let check = |evidence_present, overflowed, now| decide(Execute {
            evidence_present, overflowed, active: true, starts: 60, expires: 180, now,
        });
        assert_eq!(check(false, true, 180), InvalidEvidence);
        assert_eq!(check(true, true, 180), BatchOverflow);
        assert_eq!(check(true, false, 59), Inactive);
        assert_eq!(check(true, false, 60), ScanEvidence);
        assert_eq!(check(true, false, 180), Inactive);
    }

    #[test]
    fn compare_optional_ends_without_treating_overflow_as_latest() {
        let check = |base, candidate| decide(Candidate { evidence: evidence(base), candidate });
        assert_eq!(check(Some(1), evidence(Some(1))), ValidateObservations);
        assert_eq!(check(Some(1), evidence(Some(0))), NextEvidence);
        assert_eq!(check(Some(1), evidence(Some(u64::MAX))), NextEvidence);
        assert_eq!(check(None, evidence(None)), ValidateObservations);
        assert_eq!(check(Some(1), Evidence { lineage: 4, ..evidence(Some(2)) }), NextEvidence);
        assert_eq!(check(Some(1), Evidence { region: 4, ..evidence(Some(2)) }), NextEvidence);
        assert_eq!(decide(Observed { result: Observation::InvalidRow }), NextEvidence);
        assert_eq!(decide(Observed { result: Observation::NotRecovered }), NextEvidence);
        assert_eq!(decide(Observed { result: Observation::Recovered }), Inactive);
    }

    #[test]
    fn read_and_execution_have_different_freshness_order() {
        let read = |now| decide(Read {
            active: true, starts: 0, expires: 300, now, evidence: Some(evidence(Some(1))),
        });
        assert_eq!(read(60), Inactive);
        assert_eq!(read(61), ScanEvidence);
        assert_eq!(read(121), ScanEvidence);
        assert_eq!(read(122), Inactive);
        assert_eq!(decide(EndScan { route: Route::Authorize }), CheckWindow);
        assert_eq!(decide(EndScan { route: Route::Read }), ReadValid);
        assert_eq!(decide(EndScan { route: Route::Execute }), CheckSources);
        assert_eq!(decide(AfterSources { evidence: evidence(Some(1)), now: 122 }), EvidenceStale);
    }

    #[test]
    fn alignment_lower_and_upper_limit_and_short_circuit() {
        let check = |starts, expires, quantity| decide(Window { starts, expires, quantity, now: 60 });
        assert_eq!(check(0, 601, 1), WindowClosed);
        assert_eq!(check(61, 123, 1), WindowClosed);
        assert_eq!(check(60, 120, 1), WindowClosed);
        assert_eq!(check(60, 121, 1), ScanRegion);
        assert_eq!(check(60, 660, 1), ScanRegion);
        assert_eq!(check(60, 661, 1), WindowClosed);
        assert_eq!(check(60, 660, 0), WindowClosed);
        let aligned = u64::MAX / 60 * 60;
        assert_eq!(check(aligned, u64::MAX, 1), NumericOverflow);
        assert_eq!(check(aligned - 60, aligned, 1), WindowClosed);
        assert_eq!(check(aligned - 60, u64::MAX, 1), NumericOverflow);
    }

    #[test]
    fn active_slot_blocks_even_before_its_start() {
        let check = |active, region, expires| decide(Region { active, expires, region, requested: 7, now: 8 });
        assert_eq!(check(true, 7, 9), RegionConflict);
        assert_eq!(check(true, 7, 8), NextRegion);
        assert_eq!(check(false, 7, 9), NextRegion);
        assert_eq!(check(true, 8, 9), NextRegion);
    }

    #[test]
    fn first_eligible_reviewer_need_not_be_in_providers_region() {
        let row = |region, controller, registered| Some(Service {
            beneficiary: 1, region, controller, registered,
        });
        let provider = |row| decide(Provider { actor: 1, region: 2, first: 700, row });
        let reviewer = |row| decide(Reviewer { reviewer: 1, provider_controller: 3, first: 700, row });
        assert_eq!(provider(row(2, 3, 100)), FindReviewer { controller: 3 });
        assert_eq!(provider(row(9, 3, 100)), NextProvider);
        assert_eq!(provider(row(2, 3, 101)), NextProvider);
        assert_eq!(provider(None), SourceUnverifiable);
        assert_eq!(reviewer(row(9, 3, 100)), MissingAuthority);
        assert_eq!(reviewer(row(9, 4, 100)), DebitElectricity { reviewer_controller: 4 });
        assert_eq!(reviewer(row(9, 4, u64::MAX)), NextReviewer);
        assert_eq!(reviewer(None), MissingAuthority);
    }
}
