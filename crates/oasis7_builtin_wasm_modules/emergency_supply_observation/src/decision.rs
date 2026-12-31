//! EmergencySupply.Observe on one paid, private registry view. The host
//! checks the system event, owner and world binding. It holds all cursors,
//! latest rows, metering, snapshot keys, digests and rollback. A lookup
//! failure in the control layer never becomes a missing business row.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const PERIOD: u64 = 60;
const AGE: u64 = 600;
const BLOCK: usize = 16;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Location {
    active: bool,
    agent_id: String,
    location_id: String,
    effective_at: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Anchor {
    active: bool,
    location_id: String,
    effective_at: u64,
}

// Each row carries the private values at block entry. Shared beneficiaries
// and obligations use the last result within this block, in registry order.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Draw {
    beneficiary: String,
    obligation: String,
    balance: i64,
    normal: i64,
    electricity_per_interval: i64,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Applied {
    coverage: i64,
    balance: i64,
    normal: i64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Tick {
        now: u64,
        scheduling: bool,
    },
    // Scheduler uses the contract timestamp. Deduplicate eligible regions
    // in sorted order before probing their snapshot keys.
    Region {
        registered_at: u64,
        window: u64,
    },
    Existing {
        found: bool,
        scheduling: bool,
    },
    // Execution uses the nested registration timestamp, not the contract's.
    Service {
        region: String,
        service_region: String,
        registered_at: u64,
        window: u64,
    },
    RegistryEnd {
        count: u64,
    },
    // Look up each selected service again by its embedded obligation ID.
    Obligation {
        found: bool,
    },
    // Read latest location before testing owner currency. The anchor lookup
    // happens only after the owner and location checks both succeed.
    Source {
        current: bool,
        beneficiary: String,
        location_id: String,
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        location: Option<Location>,
    },
    Site {
        location_id: String,
        location_effective_at: u64,
        now: u64,
        registered_at: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        anchor: Option<Anchor>,
    },
    BlockedRow {
        beneficiary: String,
        candidate: String,
    },
    BlockedEnd {
        balance_present: bool,
    },
    Electricity {
        #[serde(deserialize_with = "Option::deserialize")]
        amount: Option<i64>,
    },
    // Start the projection only after validating every service. Walk all
    // services once per interval, never all intervals for one service.
    Interval {
        now: u64,
        index: u64,
    },
    Cover {
        rows: Vec<Draw>,
    },
    // After root acquisition and staging the new private snapshot.
    History {
        now: u64,
    },
    Snapshot {
        first: u64,
        index: u64,
        found: bool,
    },
    Lineage {
        found: bool,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    NotDue,
    MissingAuthority,
    Window { start: u64 },
    IncludeRegion,
    Skip,
    Schedule,
    Reuse,
    ScanRegistry,
    IncludeService,
    NeedSourceUnverifiable,
    StageServices,
    ReadLocationAndOwner,
    ReadAnchor,
    ScanBlocked,
    ReadElectricity,
    SetBalance { balance: i64 },
    NextService,
    Project { start: u64 },
    Covered { rows: Vec<Applied> },
    NumericOverflow,
    InvalidStep,
    ReadRoot,
    ReadSnapshot { start: u64 },
    ReadLineage,
    ValidateEvidence { require_shortage: bool },
    Done,
}

fn mature(registered_at: u64, window: u64) -> bool {
    registered_at.checked_add(AGE).is_some_and(|at| at <= window)
}

fn cover(rows: &[Draw]) -> Decision {
    if !(1..=BLOCK).contains(&rows.len()) {
        return Decision::InvalidStep;
    }
    let mut balances = BTreeMap::new();
    let mut totals = BTreeMap::new();
    let mut result = Vec::with_capacity(rows.len());
    for row in rows {
        let balance = balances.entry(row.beneficiary.as_str()).or_insert(row.balance);
        let normal = totals.entry(row.obligation.as_str()).or_insert(row.normal);
        let coverage = (*balance).min(row.electricity_per_interval);
        let Some(left) = balance.checked_sub(coverage) else {
            return Decision::NumericOverflow;
        };
        let Some(total) = normal.checked_add(coverage) else {
            return Decision::NumericOverflow;
        };
        *balance = left;
        *normal = total;
        result.push(Applied {
            coverage,
            balance: left,
            normal: total,
        });
    }
    Decision::Covered { rows: result }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Tick { now, scheduling } => {
            if now >= PERIOD && now.is_multiple_of(PERIOD) {
                Window { start: now - PERIOD }
            } else if scheduling {
                NotDue
            } else {
                MissingAuthority
            }
        }
        Input::Region { registered_at, window } => {
            if mature(registered_at, window) {
                IncludeRegion
            } else {
                Skip
            }
        }
        Input::Existing { found, scheduling } => match (found, scheduling) {
            (true, true) => Skip,
            (false, true) => Schedule,
            (true, false) => Reuse,
            (false, false) => ScanRegistry,
        },
        Input::Service {
            region,
            service_region,
            registered_at,
            window,
        } if region == service_region && mature(registered_at, window) => IncludeService,
        Input::Service { .. } => Skip,
        Input::RegistryEnd { count: 1..=4096 } => StageServices,
        Input::RegistryEnd { .. } => NeedSourceUnverifiable,
        Input::Obligation { found: true } => ReadLocationAndOwner,
        Input::Obligation { found: false } => NeedSourceUnverifiable,
        Input::Source {
            current: true,
            beneficiary,
            location_id,
            now,
            location: Some(row),
        } if row.active
            && row.agent_id == beneficiary
            && row.location_id == location_id
            && row.effective_at <= now => ReadAnchor,
        Input::Source { .. } => NeedSourceUnverifiable,
        Input::Site {
            location_id,
            location_effective_at,
            now,
            registered_at,
            anchor: Some(row),
        } if row.active
            && row.location_id == location_id
            && row.effective_at <= now
            && location_effective_at <= registered_at
            && row.effective_at <= registered_at => ScanBlocked,
        Input::Site { .. } => NeedSourceUnverifiable,
        Input::BlockedRow { beneficiary, candidate } if beneficiary == candidate => {
            NeedSourceUnverifiable
        }
        Input::BlockedRow { .. } => ScanBlocked,
        Input::BlockedEnd { balance_present: true } => NextService,
        Input::BlockedEnd { balance_present: false } => ReadElectricity,
        // A missing Paged balance is zero, with no fallback to the Hot view.
        Input::Electricity { amount } => SetBalance {
            balance: amount.unwrap_or_default().max(0),
        },
        Input::Interval { now, index: index @ 0..=9 } => match now.checked_add(index * PERIOD) {
            Some(start) => Project { start },
            None => NumericOverflow,
        },
        Input::Interval { index: 10, .. } => ReadRoot,
        Input::Interval { .. } => InvalidStep,
        Input::Cover { rows } => cover(&rows),
        Input::History { now } => match now.checked_sub(3 * PERIOD) {
            Some(start) => ReadSnapshot { start },
            None => Done,
        },
        Input::Snapshot { index: 3.., .. } => InvalidStep,
        Input::Snapshot { found: false, .. } => Done,
        Input::Snapshot { index: 2, .. } => ReadLineage,
        Input::Snapshot { first, index, .. } => match first.checked_add((index + 1) * PERIOD) {
            Some(start) => ReadSnapshot { start },
            None => NumericOverflow,
        },
        Input::Lineage { found: false } => NeedSourceUnverifiable,
        // The shared evidence validator may reject the evidence without
        // invalidating the observation. Both Ok(true) and Ok(false) qualify.
        Input::Lineage { found: true } => ValidateEvidence {
            require_shortage: false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Anchor, Applied, Decision::*, Draw, Input::*, Location, decide};

    #[test]
    fn scheduling_and_execution_distinguish_invalid_ticks_and_duplicates() {
        let tick = |now, scheduling| decide(Tick { now, scheduling });
        for now in [0, 59, 61] {
            assert_eq!(tick(now, true), NotDue);
            assert_eq!(tick(now, false), MissingAuthority);
        }
        assert_eq!(tick(60, false), Window { start: 0 });
        assert_eq!(tick(660, true), Window { start: 600 });
        let key = |found, scheduling| decide(Existing { found, scheduling });
        assert_eq!(key(true, true), Skip);
        assert_eq!(key(false, true), Schedule);
        assert_eq!(key(true, false), Reuse);
        assert_eq!(key(false, false), ScanRegistry);
    }

    #[test]
    fn maturity_is_checked_again_for_the_complete_region_registry() {
        let due = |registered_at| decide(Region { registered_at, window: 700 });
        assert_eq!(due(100), IncludeRegion);
        assert_eq!(due(101), Skip);
        assert_eq!(due(u64::MAX), Skip);
        let row = |id: &str, registered_at| {
            decide(Service {
                region: "R".into(),
                service_region: id.into(),
                registered_at,
                window: 700,
            })
        };
        assert_eq!(row("R", 100), IncludeService);
        assert_eq!(row("r", 100), Skip);
        assert_eq!(row("R", 101), Skip);
        for count in [1, 4096] {
            assert_eq!(decide(RegistryEnd { count }), StageServices);
        }
        for count in [0, 4097] {
            assert_eq!(decide(RegistryEnd { count }), NeedSourceUnverifiable);
        }
    }

    #[test]
    fn latest_location_and_anchor_must_also_predate_registration() {
        assert_eq!(decide(Obligation { found: false }), NeedSourceUnverifiable);
        let source = |current, effective_at| {
            decide(Source {
                current,
                beneficiary: "b".into(),
                location_id: "site".into(),
                now: 720,
                location: Some(Location {
                    active: true,
                    agent_id: "b".into(),
                    location_id: "site".into(),
                    effective_at,
                }),
            })
        };
        assert_eq!(source(false, 60), NeedSourceUnverifiable);
        assert_eq!(source(true, 721), NeedSourceUnverifiable);
        assert_eq!(source(true, 61), ReadAnchor);
        let site = |location_effective_at, effective_at| {
            decide(Site {
                location_id: "site".into(),
                location_effective_at,
                now: 720,
                registered_at: 60,
                anchor: Some(Anchor {
                    active: true,
                    location_id: "site".into(),
                    effective_at,
                }),
            })
        };
        assert_eq!(site(61, 60), NeedSourceUnverifiable);
        assert_eq!(site(60, 61), NeedSourceUnverifiable);
        assert_eq!(site(60, 60), ScanBlocked);
    }

    #[test]
    fn only_the_first_eligible_row_reads_beneficiary_power() {
        let blocked = |id: &str| {
            decide(BlockedRow { beneficiary: "b".into(), candidate: id.into() })
        };
        assert_eq!(blocked(" b"), ScanBlocked);
        assert_eq!(blocked("b"), NeedSourceUnverifiable);
        let end = |balance_present| decide(BlockedEnd { balance_present });
        assert_eq!(end(true), NextService);
        assert_eq!(end(false), ReadElectricity);
        for amount in [None, Some(-1), Some(i64::MIN)] {
            assert_eq!(decide(Electricity { amount }), SetBalance { balance: 0 });
        }
    }

    fn draw(id: &str, balance: i64, normal: i64) -> Draw {
        Draw {
            beneficiary: "b".into(),
            obligation: id.into(),
            balance,
            normal,
            electricity_per_interval: 4,
        }
    }

    #[test]
    fn split_and_unsplit_blocks_share_power_in_registry_order() {
        let a = Applied { coverage: 4, balance: 2, normal: 11 };
        let b = Applied { coverage: 2, balance: 0, normal: 3 };
        let rows = vec![draw("a", 6, 7), draw("b", 6, 1)];
        let result = decide(Cover { rows });
        assert_eq!(result, Covered { rows: vec![a, b] });
        let Covered { mut rows } = cover_one("a", 6, 7) else {
            panic!("missing first coverage")
        };
        let Covered { rows: rest } = cover_one("b", rows[0].balance, 1) else {
            panic!("missing second coverage")
        };
        rows.extend(rest);
        assert_eq!(result, Covered { rows });
    }

    fn cover_one(id: &str, balance: i64, normal: i64) -> super::Decision {
        decide(Cover { rows: vec![draw(id, balance, normal)] })
    }

    #[test]
    fn no_partial_projection_on_late_overflow_or_bad_block() {
        let rows = vec![draw("a", 8, i64::MAX - 4), draw("a", 8, i64::MAX - 4)];
        assert_eq!(decide(Cover { rows }), NumericOverflow);
        assert_eq!(decide(Cover { rows: Vec::new() }), InvalidStep);
        let rows = (0..17).map(|_| draw("a", 8, 0)).collect();
        assert_eq!(decide(Cover { rows }), InvalidStep);
        let interval = |now, index| decide(Interval { now, index });
        assert_eq!(interval(660, 0), Project { start: 660 });
        assert_eq!(interval(660, 9), Project { start: 1200 });
        assert_eq!(interval(660, 10), ReadRoot);
        assert_eq!(interval(660, 11), InvalidStep);
        assert_eq!(interval(u64::MAX, 1), NumericOverflow);
    }

    #[test]
    fn only_three_consecutive_snapshots_require_lineage() {
        assert_eq!(decide(History { now: 120 }), Done);
        assert_eq!(decide(History { now: 840 }), ReadSnapshot { start: 660 });
        let prior = |index, found| decide(Snapshot { first: 660, index, found });
        assert_eq!(prior(0, true), ReadSnapshot { start: 720 });
        assert_eq!(prior(1, true), ReadSnapshot { start: 780 });
        assert_eq!(prior(1, false), Done);
        assert_eq!(prior(2, true), ReadLineage);
        assert_eq!(decide(Lineage { found: false }), NeedSourceUnverifiable);
        assert_eq!(
            decide(Lineage { found: true }),
            ValidateEvidence { require_shortage: false }
        );
    }
}
