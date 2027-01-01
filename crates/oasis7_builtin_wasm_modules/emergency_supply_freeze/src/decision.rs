//! Freeze against a single paid snapshot. Keys are exact equality classes
//! within the call chain, never hashes. After CheckActive require Execute
//! from emergency.supply_authorization (including source validation).
//! Use the same evidence, authorization and actor for the rest of the call.
//! Exhaust each ordered scan unless rejected or the first provider is found.
//! Missing required need rows, read errors and budget failures abort the frame.
//! Stage each Include with the original full need. Only publish the complete
//! ledger, demands, authorization balance and evidence ID atomically. Run
//! emergency.supply_allocation over the entire frozen domain, never per page.
use serde::{Deserialize, Serialize};

type Key = u64;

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
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Service {
    beneficiary: Key,
    region: Key,
    location: Key,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Authorization { present: bool },
    Candidate { current: Evidence, other: Evidence },
    EndEvidence { current: Evidence },
    Coverage { present: bool },
    Window { actor: Key, provider: Key, starts: u64, now: u64 },
    Batch { authorization: Key, requested: Key },
    Provider {
        actor: Key,
        region: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Service>,
    },
    Need { interval_start: u64, now: u64 },
    Demand {
        #[serde(deserialize_with = "Option::deserialize")]
        snapshot: Option<i64>,
        normal: i64,
        minimum: i64,
        fulfilled: i64,
        reserved: i64,
        location: Key,
        provider_location: Key,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Inactive,
    CheckActive,
    SnapshotConflict,
    NextEvidence,
    InvalidEvidence,
    ReadCoverage { region: Key, window_start: u64 },
    SourceUnverifiable,
    CheckWindow,
    WindowClosed,
    InvalidHistory,
    ScanBatches,
    NextBatch,
    NextProvider,
    ScanNeeds { provider_location: Key },
    Skip,
    ReadSnapshotEntry,
    NumericOverflow,
    UnsupportedResourcePath,
    Include { remaining: i64 },
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Authorization { present: false } => Inactive,
        Input::Authorization { present: true } => CheckActive,
        Input::Candidate { current, other } => {
            if other.region == current.region && other.lineage == current.lineage
                && other.end() > current.end()
            {
                SnapshotConflict
            } else {
                NextEvidence
            }
        }
        Input::EndEvidence { current } => match current.last_start {
            None => InvalidEvidence,
            Some(window_start) => ReadCoverage { region: current.region, window_start },
        },
        Input::Coverage { present: false } => SourceUnverifiable,
        Input::Coverage { present: true } => CheckWindow,
        Input::Window { actor, provider, starts, now } => {
            if actor != provider {
                return WindowClosed;
            }
            // Authorize checked starts + 600. Reject impossible stored history.
            match starts.checked_add(60) {
                None => InvalidHistory,
                Some(boundary) if now < boundary => WindowClosed,
                Some(_) => ScanBatches,
            }
        }
        Input::Batch { authorization, requested } => {
            if authorization == requested { WindowClosed } else { NextBatch }
        }
        Input::Provider { actor, region, row } => match row {
            None => SourceUnverifiable,
            Some(s) if s.beneficiary == actor && s.region == region => {
                ScanNeeds { provider_location: s.location }
            }
            Some(_) => NextProvider,
        },
        Input::Need { interval_start, now } => {
            if interval_start < now { Skip } else { ReadSnapshotEntry }
        }
        Input::Demand { snapshot, normal, minimum, fulfilled, reserved, location, provider_location } => {
            if snapshot != Some(normal) {
                return SnapshotConflict;
            }
            let Some(remaining) = minimum.checked_sub(normal)
                .and_then(|x| x.checked_sub(fulfilled))
                .and_then(|x| x.checked_sub(reserved))
                .map(|x| x.max(0))
            else {
                return NumericOverflow;
            };
            if remaining > 0 && location != provider_location {
                UnsupportedResourcePath
            } else {
                Include { remaining }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Evidence, Input::*, Service, decide};

    fn evidence(last_start: Option<u64>) -> Evidence {
        Evidence { region: 7, lineage: 1, last_start }
    }

    #[test]
    fn only_strictly_newer_in_scope_conflicts() {
        let check = |other| decide(Candidate { current: evidence(Some(60)), other });
        assert_eq!(decide(Authorization { present: false }), Inactive);
        assert_eq!(decide(Authorization { present: true }), CheckActive);
        assert_eq!(check(evidence(Some(59))), NextEvidence);
        assert_eq!(check(evidence(Some(60))), NextEvidence);
        assert_eq!(check(evidence(Some(61))), SnapshotConflict);
        assert_eq!(check(evidence(Some(u64::MAX))), NextEvidence);
        assert_eq!(check(Evidence { lineage: 2, ..evidence(Some(61)) }), NextEvidence);
        assert_eq!(check(Evidence { region: 8, ..evidence(Some(61)) }), NextEvidence);
    }

    #[test]
    fn coverage_uses_start_and_precedes_window() {
        assert_eq!(decide(EndEvidence { current: evidence(None) }), InvalidEvidence);
        assert_eq!(decide(EndEvidence { current: evidence(Some(9)) }),
                   ReadCoverage { region: 7, window_start: 9 });
        assert_eq!(decide(Coverage { present: false }), SourceUnverifiable);
        assert_eq!(decide(Coverage { present: true }), CheckWindow);
    }

    #[test]
    fn first_minute_and_duplicate_batch() {
        let check = |actor, starts, now| decide(Window { actor, provider: 1, starts, now });
        assert_eq!(check(2, 120, 180), WindowClosed);
        assert_eq!(check(1, 120, 179), WindowClosed);
        assert_eq!(check(1, 120, 180), ScanBatches);
        assert_eq!(check(1, u64::MAX, 0), InvalidHistory);
        assert_eq!(decide(Batch { authorization: 2, requested: 1 }), NextBatch);
        assert_eq!(decide(Batch { authorization: 1, requested: 1 }), WindowClosed);
    }

    #[test]
    fn first_matching_service_supplies_location_without_age_filter() {
        let check = |row| decide(Provider { actor: 2, region: 7, row });
        let row = |beneficiary, region| Some(Service { beneficiary, region, location: 4 });
        assert_eq!(check(row(1, 7)), NextProvider);
        assert_eq!(check(row(2, 1)), NextProvider);
        assert_eq!(check(row(2, 7)), ScanNeeds { provider_location: 4 });
        assert_eq!(check(None), SourceUnverifiable);
    }

    fn demand(snapshot: Option<i64>, normal: i64, minimum: i64, fulfilled: i64,
              reserved: i64, location: u64) -> super::Decision {
        decide(Demand { snapshot, normal, minimum, fulfilled, reserved, location, provider_location: 1 })
    }

    #[test]
    fn only_expired_is_skipped_and_uncovered_fails_first() {
        let check = |interval_start| decide(Need { interval_start, now: 7 });
        assert_eq!(check(6), Skip);
        assert_eq!(check(7), ReadSnapshotEntry);
        assert_eq!(check(8), ReadSnapshotEntry);
        assert_eq!(demand(None, 0, 1, 0, 0, 2), SnapshotConflict);
        assert_eq!(demand(Some(0), 1, i64::MIN, 0, 0, 2), SnapshotConflict);
    }

    #[test]
    fn each_subtraction_checked_before_clamp() {
        assert_eq!(demand(Some(1), 1, i64::MIN, 0, 0, 2), NumericOverflow);
        assert_eq!(demand(Some(0), 0, i64::MIN, 1, 0, 2), NumericOverflow);
        assert_eq!(demand(Some(0), 0, i64::MIN, 0, 1, 2), NumericOverflow);
        assert_eq!(demand(Some(2), 2, 1, 0, -2, 1), Include { remaining: 1 });
    }

    #[test]
    fn zero_is_included_even_at_another_location() {
        assert_eq!(demand(Some(2), 2, 6, 1, 3, 2), Include { remaining: 0 });
        assert_eq!(demand(Some(2), 2, 5, 1, 3, 2), Include { remaining: 0 });
        assert_eq!(demand(Some(2), 2, 9, 1, 3, 2), UnsupportedResourcePath);
        assert_eq!(demand(Some(2), 2, 9, 1, 3, 1), Include { remaining: 3 });
    }
}
