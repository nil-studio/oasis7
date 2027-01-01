//! Bind each step to one authorization, actor, paid snapshot and ordered
//! request. Keys are local equality classes of exact untrimmed bytes, with
//! inverse lookups. The host retains native need_key and snapshot_key,
//! ordered sets, authority and atomic staging. Abort on read or budget error.
//! After CheckActive require emergency.supply_authorization Execute through
//! Active, including current sources. Never substitute the read-side check.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Pass {
    Verify,
    Stage,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    beneficiary: Key,
    region: Key,
    controller: Key,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dimensions {
    controller: Key,
    location: Key,
}

#[derive(Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Seed {
    // From the second service read, including the embedded obligation ID.
    // The ledger key still comes from the input obligation and interval.
    obligation: Key,
    controller: Key,
    location: Key,
    beneficiary: Key,
    minimum: i64,
    public_critical: bool,
    interval: u64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Authorization {
        present: bool,
    },
    Active {
        starts: u64,
        now: u64,
        total: u64,
        evidence_region: Key,
        last_start: u64,
    },
    Coverage {
        present: bool,
    },
    Service {
        actor: Key,
        region: Key,
        provider_controller: Key,
        reviewer_controller: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Scope>,
    },
    Membership {
        present: bool,
        pass: Pass,
        index: u64,
        total: u64,
        interval: u64,
        starts: u64,
        expires: u64,
    },
    // Clone requested and union all incoming need keys. Scan the ORIGINAL
    // requested set for ledger rows. A missing row still counts as a key.
    History {
        #[serde(deserialize_with = "Option::deserialize")]
        obligation: Option<Key>,
    },
    // Add the input obligations, then scan that distinct ordered set twice
    // against current services. Finish controllers before starting locations.
    Dimension {
        locations: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Dimensions>,
    },
    // Exact final set lengths. Complete all reads even above a threshold.
    Counts {
        requested: u64,
        controllers: u64,
        locations: u64,
    },
    Ledger {
        seed: Seed,
        #[serde(deserialize_with = "Option::deserialize")]
        existing_minimum: Option<i64>,
    },
    // Echo ReadNormal's seed after indexing the same interval coverage map.
    Normal {
        #[serde(deserialize_with = "Option::deserialize")]
        seed: Option<Seed>,
        normal: i64,
    },
    Staged {
        index: u64,
        total: u64,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidStep,
    AuthorizationInactive,
    CheckActive,
    WindowClosed,
    ReadCoverage { region: Key, start: u64 },
    NeedSourceUnverifiable,
    ReadService { pass: Pass, index: u64 },
    ScopeMismatch,
    CheckMembership,
    CollectDistinct,
    IncludeObligation { key: Key },
    IncludeController { key: Key },
    IncludeLocation { key: Key },
    Skip,
    // Successful terminal result. Mark (authorization region, starts),
    // return overflowed:<authorization_id>, do not stage any need.
    MarkOverflow,
    ReadLedger,
    SnapshotConflict,
    ReadNormal { seed: Option<Seed> },
    // Preserve all fields except normal_coverage on refresh. In both
    // cases insert the same key into requested before advancing.
    RefreshAndRequest { normal: i64 },
    InsertAndRequest {
        seed: Seed,
        normal: i64,
        fulfilled: i64,
        reserved: i64,
    },
    Complete,
}

fn advance(pass: Pass, index: u64, total: u64) -> Decision {
    use self::Decision::*;
    if index >= total {
        return InvalidStep;
    }
    let index = index + 1;
    if index < total {
        ReadService { pass, index }
    } else {
        match pass {
            Pass::Verify => CollectDistinct,
            Pass::Stage => Complete,
        }
    }
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I, Pass::*};

    match input {
        I::Authorization { present: false } => AuthorizationInactive,
        I::Authorization { present: true } => CheckActive,
        I::Active {
            starts,
            now,
            total,
            evidence_region,
            last_start,
        } => {
            if now < starts || now - starts >= 60 || total == 0 {
                WindowClosed
            } else {
                ReadCoverage {
                    region: evidence_region,
                    start: last_start,
                }
            }
        }
        I::Coverage { present: false } | I::Service { row: None, .. } => NeedSourceUnverifiable,
        I::Coverage { present: true } => ReadService {
            pass: Verify,
            index: 0,
        },
        I::Service {
            actor,
            region,
            provider_controller,
            reviewer_controller,
            row: Some(s),
        } => {
            if s.beneficiary != actor
                || s.region != region
                || s.controller == provider_controller
                || s.controller == reviewer_controller
            {
                ScopeMismatch
            } else {
                CheckMembership
            }
        }
        I::Membership {
            present,
            pass,
            index,
            total,
            interval,
            starts,
            expires,
        } => {
            if index >= total {
                return InvalidStep;
            }
            if !present
                || !interval.is_multiple_of(60)
                || interval < starts
                || interval - starts < 60
                || interval.checked_add(60).is_none_or(|end| end > expires)
            {
                ScopeMismatch
            } else {
                match pass {
                    Verify => advance(Verify, index, total),
                    Stage => ReadLedger,
                }
            }
        }
        I::History { obligation } => obligation.map_or(Skip, |key| IncludeObligation { key }),
        I::Dimension { row: None, .. } => Skip,
        I::Dimension {
            locations,
            row: Some(row),
        } => {
            if locations {
                IncludeLocation { key: row.location }
            } else {
                IncludeController { key: row.controller }
            }
        }
        I::Counts {
            requested,
            controllers,
            locations,
        } => {
            if requested > 4096 || controllers > 1024 || locations > 64 {
                MarkOverflow
            } else {
                ReadService {
                    pass: Stage,
                    index: 0,
                }
            }
        }
        I::Ledger {
            seed,
            existing_minimum,
        } => match existing_minimum {
            Some(old) if old != seed.minimum => SnapshotConflict,
            Some(_) => ReadNormal { seed: None },
            None => ReadNormal { seed: Some(seed) },
        },
        I::Normal { seed: None, normal } => RefreshAndRequest { normal },
        I::Normal {
            seed: Some(seed),
            normal,
        } => InsertAndRequest {
            seed,
            normal,
            fulfilled: 0,
            reserved: 0,
        },
        I::Staged { index, total } => advance(Stage, index, total),
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Dimensions, Input as I, Pass::*, Scope, Seed, decide};

    #[test]
    fn first_window_and_latest_snapshot() {
        let step = |now, total| {
            decide(I::Active {
                starts: 120,
                now,
                total,
                evidence_region: 7,
                last_start: 60,
            })
        };
        assert_eq!(decide(I::Authorization { present: true }), CheckActive);
        assert_eq!(step(119, 1), WindowClosed);
        assert_eq!(step(120, 0), WindowClosed);
        assert_eq!(step(179, 1), ReadCoverage { region: 7, start: 60 });
        assert_eq!(step(180, 1), WindowClosed);
        assert_eq!(decide(I::Coverage { present: false }), NeedSourceUnverifiable);
    }

    #[test]
    fn service_checks_precede_membership_in_both_passes() {
        let check = |controller: Option<u64>| {
            decide(I::Service {
                actor: 1,
                region: 2,
                provider_controller: 3,
                reviewer_controller: 4,
                row: controller.map(|controller| Scope {
                    beneficiary: 1,
                    region: 2,
                    controller,
                }),
            })
        };
        assert_eq!(check(None), NeedSourceUnverifiable);
        assert_eq!(check(Some(3)), ScopeMismatch);
        assert_eq!(check(Some(4)), ScopeMismatch);
        assert_eq!(check(Some(5)), CheckMembership);
    }

    #[test]
    fn interval_end_is_inclusive_and_writes_wait_for_counts() {
        let row = |pass, present, interval, expires| {
            decide(I::Membership {
                pass,
                index: 0,
                total: 1,
                present,
                interval,
                starts: 120,
                expires,
            })
        };
        assert_eq!(row(Verify, true, 120, 240), ScopeMismatch);
        assert_eq!(row(Verify, true, 181, 300), ScopeMismatch);
        assert_eq!(row(Verify, true, 180, 239), ScopeMismatch);
        assert_eq!(row(Verify, true, 180, 240), CollectDistinct);
        assert_eq!(row(Stage, false, 180, 240), ScopeMismatch);
        assert_eq!(row(Stage, true, 180, 240), ReadLedger);
        assert_eq!(row(Stage, true, u64::MAX - 15, u64::MAX), ScopeMismatch);
    }

    #[test]
    fn history_and_current_service_dimensions_are_independent() {
        let history = |obligation| decide(I::History { obligation });
        let read = |locations, row| decide(I::Dimension { locations, row });
        let service = || {
            Some(Dimensions {
                controller: 8,
                location: 9,
            })
        };
        assert_eq!(history(None), Skip);
        assert_eq!(history(Some(7)), IncludeObligation { key: 7 });
        assert_eq!(read(false, None), Skip);
        assert_eq!(read(false, service()), IncludeController { key: 8 });
        assert_eq!(read(true, service()), IncludeLocation { key: 9 });
    }

    #[test]
    fn each_distinct_limit_is_inclusive() {
        let counts = |requested, controllers, locations| {
            decide(I::Counts {
                requested,
                controllers,
                locations,
            })
        };
        assert_eq!(counts(4097, 1, 1), MarkOverflow);
        assert_eq!(counts(4096, 1025, 1), MarkOverflow);
        assert_eq!(counts(4096, 1024, 65), MarkOverflow);
        assert_eq!(counts(4096, 1024, 64), ReadService { pass: Stage, index: 0 });
    }

    #[test]
    fn only_new_rows_start_with_empty_balances() {
        let seed = || Seed {
            obligation: 7,
            controller: 8,
            location: 9,
            beneficiary: 1,
            minimum: 12,
            public_critical: true,
            interval: 180,
        };
        let ledger = |existing_minimum| {
            decide(I::Ledger {
                seed: seed(),
                existing_minimum,
            })
        };
        let value = |seed| decide(I::Normal { seed, normal: 3 });
        assert_eq!(ledger(Some(11)), SnapshotConflict);
        assert_eq!(ledger(Some(12)), ReadNormal { seed: None });
        assert_eq!(value(None), RefreshAndRequest { normal: 3 });
        assert_eq!(ledger(None), ReadNormal { seed: Some(seed()) });
        assert!(matches!(
            value(Some(seed())),
            InsertAndRequest {
                fulfilled: 0,
                reserved: 0,
                ..
            }
        ));
        assert_eq!(decide(I::Staged { index: 0, total: 1 }), Complete);
    }
}
