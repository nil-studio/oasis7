//! One bounded probe per slot or route. Bind every continuation to the same
//! job, slot and snapshot. Keys are exact untrimmed string equality classes,
//! never hashes. Keep inverse mappings and native iteration order outside.
//! Count every mounted row once for capacity and Paged, even past the cap.
//! For Hot wear stop at Debit and advance the preview before the next job.
use serde::{Deserialize, Serialize};

type Key = u64;
const BASE: u64 = 2;
const DEFAULT_LIMIT: u64 = 4;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Item {
    LogisticsDrone,
    SensorPack,
    ModuleRack,
    FactoryCore,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Target {
    Route { id: Key },
    Agent { id: Key },
    Site { id: Key },
    Factory {},
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Source {
    Site { id: Key },
    Agent { id: Key },
    Factory { id: Key },
    World {},
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Location {
    active: bool,
    id: Key,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Probe {
    Start {},
    Route {
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Key>,
    },
    Factory {
        #[serde(deserialize_with = "Option::deserialize")]
        site: Option<Key>,
    },
    Locations {
        #[serde(deserialize_with = "Option::deserialize")]
        agent: Option<Location>,
        #[serde(deserialize_with = "Option::deserialize")]
        site: Option<Location>,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slot {
    outer_key: Key,
    item: Item,
    active: bool,
    units: u32,
    owner: Key,
    target: Target,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Limit {
    Admission {},
    Quote { path_bound: bool, distance_km: i64 },
    Profile { hard_cap: u64 },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    // A blocked quote with retained metadata still has a plan.
    Path {
        quote: bool,
        has_plan: bool,
        request_has_routes: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        legacy: Option<Key>,
    },
    Registry {
        wear: bool,
        decoded: bool,
    },
    Slot {
        slot: Slot,
        requester: Key,
        source: Source,
        #[serde(deserialize_with = "Option::deserialize")]
        legacy: Option<Key>,
        probe: Probe,
        wear: bool,
    },
    Capacity {
        limit: Limit,
        pending: u64,
        matched: u64,
    },
    // Before settlement, only with registry key present. Freeze included
    // rows in (ready_at, priority, job_id) order, not interned key order.
    Due {
        ready_at: u64,
        now: u64,
        distance_km: i64,
    },
    Hot {
        settled: bool,
        distance_km: i64,
    },
    Receipt {
        found: bool,
    },
    Paged {
        distance_km: i64,
    },
    PagedEnd {
        matched: u64,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidStep,
    Path { legacy: Option<Key>, requested: bool },
    DecodeBase,
    DecodePreview,
    PropagateError,
    ZeroMatches,
    ReadReceipt,
    Replay,
    ScanAll,
    ScanFirst,
    NextRoute,
    ReadFactory { id: Key },
    ReadLocations { agent: Key, site: Key },
    NextSlot { matched: bool },
    Debit {
        outer_key: Key,
        remaining: u32,
        retired: bool,
    },
    Capacity { max_in_flight: u64, available: bool },
    Freeze,
    Unsupported,
    Skip,
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I};

    match input {
        I::Path {
            quote,
            has_plan,
            request_has_routes,
            legacy,
        } => {
            if !quote && !has_plan {
                return InvalidStep;
            }
            Path {
                legacy: legacy.filter(|_| quote || !request_has_routes),
                requested: !has_plan,
            }
        }
        I::Registry { wear, decoded } => match (wear, decoded) {
            (true, false) => PropagateError,
            (true, true) => ReadReceipt,
            (false, false) => ZeroMatches,
            (false, true) => ScanAll,
        },
        I::Slot {
            slot,
            requester,
            source,
            legacy,
            probe,
            wear,
        } => {
            if !matches!(slot.item, Item::LogisticsDrone) || !slot.active || slot.units == 0 {
                return NextSlot { matched: false };
            }
            let matched = match slot.target {
                Target::Factory {} => false,
                Target::Agent { id } => id == requester,
                Target::Route { id } => match probe {
                    _ if legacy == Some(id) => true,
                    Probe::Start {} => return NextRoute,
                    Probe::Route { row: None } => false,
                    Probe::Route { row: Some(row) } if row == id => true,
                    Probe::Route { .. } => return NextRoute,
                    _ => return InvalidStep,
                },
                Target::Site { id } => match source {
                    Source::Site { id: from } => id == from,
                    Source::World {} => slot.owner == requester,
                    Source::Factory { id: factory } => match probe {
                        Probe::Start {} => return ReadFactory { id: factory },
                        Probe::Factory { site } => site == Some(id),
                        _ => return InvalidStep,
                    },
                    Source::Agent { id: agent } => match probe {
                        Probe::Start {} => return ReadLocations { agent, site: id },
                        Probe::Locations { agent, site } => {
                            matches!((agent, site), (Some(a), Some(s))
                                if a.active && s.active && a.id == s.id && slot.owner == requester)
                        }
                        _ => return InvalidStep,
                    },
                },
            };
            if !wear || !matched {
                return NextSlot { matched };
            }
            Debit {
                outer_key: slot.outer_key,
                remaining: slot.units - 1,
                retired: slot.units == 1,
            }
        }
        I::Capacity {
            limit,
            pending,
            matched,
        } => {
            let (hard, bypass) = match limit {
                Limit::Admission {} => (DEFAULT_LIMIT, false),
                Limit::Quote {
                    path_bound,
                    distance_km,
                } => (DEFAULT_LIMIT, !path_bound && distance_km <= 0),
                Limit::Profile { hard_cap } => (hard_cap.max(BASE), false),
            };
            let max_in_flight = BASE.saturating_add(matched).min(hard);
            Capacity {
                max_in_flight,
                available: bypass || pending < max_in_flight,
            }
        }
        I::Due {
            ready_at,
            now,
            distance_km,
        } if ready_at <= now && distance_km > 0 => Freeze,
        I::Hot {
            settled: true,
            distance_km,
        } if distance_km > 0 => DecodePreview,
        I::Receipt { found: true } => Replay,
        I::Receipt { found: false } => ScanFirst,
        I::Paged { distance_km } if distance_km > 0 => DecodeBase,
        I::PagedEnd { matched } if matched > 0 => Unsupported,
        I::Due { .. } | I::Hot { .. } | I::Paged { .. } | I::PagedEnd { .. } => Skip,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Decision, Decision::*, Input as I, Item, Limit, Location, Probe, Slot, Source, Target,
        decide,
    };

    fn slot(target: Target, source: Source, probe: Probe, units: u32, wear: bool) -> Decision {
        decide(I::Slot {
            slot: Slot {
                outer_key: 7,
                item: Item::LogisticsDrone,
                active: true,
                units,
                owner: 1,
                target,
            },
            requester: 1,
            source,
            legacy: Some(2),
            probe,
            wear,
        })
    }

    #[test]
    fn multi_hop_legacy_is_quote_only() {
        let path = |quote| {
            decide(I::Path {
                quote,
                has_plan: true,
                request_has_routes: true,
                legacy: Some(2),
            })
        };
        assert!(matches!(path(false), Path { legacy: None, .. }));
        assert!(matches!(path(true), Path { legacy: Some(2), .. }));
    }

    #[test]
    fn stop_on_first_route_match() {
        let scan = |id, probe| slot(Target::Route { id }, Source::World {}, probe, 3, false);
        let hit = NextSlot { matched: true };
        assert_eq!(scan(2, Probe::Start {}), hit);
        assert_eq!(scan(3, Probe::Route { row: Some(2) }), NextRoute);
        assert_eq!(scan(3, Probe::Route { row: Some(3) }), hit);
        assert_eq!(scan(3, Probe::Route { row: None }), NextSlot { matched: false });
    }

    #[test]
    fn source_agent_and_site_must_both_be_active() {
        let scan = |p| slot(Target::Site { id: 5 }, Source::Agent { id: 9 }, p, 3, false);
        let pair = |active| Probe::Locations {
            agent: Some(Location { id: 7, active }),
            site: Some(Location { id: 7, active: true }),
        };
        assert_eq!(scan(Probe::Start {}), ReadLocations { agent: 9, site: 5 });
        assert_eq!(scan(pair(false)), NextSlot { matched: false });
        assert_eq!(scan(pair(true)), NextSlot { matched: true });
    }

    #[test]
    fn first_live_row_debits_outer_key() {
        let wear = |n| {
            let target = Target::Agent { id: 1 };
            slot(target, Source::World {}, Probe::Start {}, n, true)
        };
        assert_eq!(wear(0), NextSlot { matched: false });
        assert!(matches!(wear(2), Debit { remaining: 1, .. }));
        assert_eq!(
            wear(1),
            Debit {
                outer_key: 7,
                remaining: 0,
                retired: true,
            }
        );
    }

    #[test]
    fn only_unbound_local_quote_bypasses_full_cap() {
        let full = |limit| {
            decide(I::Capacity {
                limit,
                pending: 4,
                matched: u64::MAX,
            })
        };
        let quote = |path_bound| Limit::Quote {
            path_bound,
            distance_km: 0,
        };
        let admission = full(Limit::Admission {});
        assert_eq!(admission, full(quote(true)));
        assert_eq!(
            full(quote(false)),
            Capacity {
                max_in_flight: 4,
                available: true,
            }
        );
        assert!(matches!(admission, Capacity { available: false, .. }));
    }

    #[test]
    fn hot_replay_precedes_scan_and_preserves_decode_errors() {
        let failed = |wear| decide(I::Registry { wear, decoded: false });
        assert_eq!(failed(true), PropagateError);
        assert_eq!(failed(false), ZeroMatches);
        assert_eq!(decide(I::Receipt { found: true }), Replay);
        assert_eq!(decide(I::Receipt { found: false }), ScanFirst);
    }

    #[test]
    fn due_is_inclusive_but_paged_does_not_consume() {
        let due = |distance_km| {
            decide(I::Due {
                ready_at: 7,
                now: 7,
                distance_km,
            })
        };
        assert_eq!(due(0), Skip);
        assert_eq!(due(1), Freeze);
        assert_eq!(decide(I::Paged { distance_km: 1 }), DecodeBase);
        assert_eq!(decide(I::PagedEnd { matched: 1 }), Unsupported);
    }
}
