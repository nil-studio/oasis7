//! One paid registration or availability step. The host binds the same
//! request and cursor throughout, hashes the normalized tuple, and owns
//! authorization, metering, latest-row reads and all event publication.
use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    Urgent,
    Standard,
}

// Ledger strings are the full MaterialLedgerId wire values, including
// namespace. Only the requested material is normalized, before hashing.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RouteTuple {
    from_ledger: String,
    to_ledger: String,
    kind: String,
    distance_km: i64,
    priority: Priority,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    RegisterLogisticsRoute {
        requester_exists: bool,
    },
    Endpoints {
        from_ledger: String,
        to_ledger: String,
    },
    Terms {
        raw_kind: String,
        distance_km: i64,
        capacity_units: i64,
        tariff_electricity_per_unit: i64,
    },
    // Hot visits values first, then checks the computed outer key once.
    HotRow {
        requested: RouteTuple,
        stored: RouteTuple,
    },
    HotKeyLookup {
        exists: bool,
    },
    // Paged visits base then same-Tick rows, paying once per row.
    PagedRow {
        route_id: String,
        outer_key: String,
        requested: RouteTuple,
        stored: RouteTuple,
    },
    PagedExhausted,
    SetLogisticsRouteAvailability {
        requester_exists: bool,
    },
    AvailabilityLookup {
        exists: bool,
    },
    Owner {
        requester_agent_id: String,
        owner_agent_id: String,
        available: bool,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    MissingAgent,
    ReadEndpoints,
    SameLedger,
    ReserveKind,
    EmptyKind,
    InvalidDistance,
    InvalidCapacity,
    InvalidTariff,
    HashRoute { normalized_kind: String },
    Duplicate,
    NextRow,
    Register { available: bool },
    LookupRoute,
    MissingRoute,
    ReadOwner,
    RequiresOwner,
    ChangeAvailability { available: bool },
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::RegisterLogisticsRoute { requester_exists }
        | Input::SetLogisticsRouteAvailability { requester_exists }
            if !requester_exists =>
        {
            MissingAgent
        }
        Input::RegisterLogisticsRoute { .. } => ReadEndpoints,
        Input::Endpoints {
            from_ledger,
            to_ledger,
        } => {
            if from_ledger == to_ledger {
                SameLedger
            } else {
                ReserveKind
            }
        }
        Input::Terms {
            raw_kind,
            distance_km,
            capacity_units,
            tariff_electricity_per_unit,
        } => {
            let normalized_kind = raw_kind.trim().to_ascii_lowercase();
            if normalized_kind.is_empty() {
                EmptyKind
            } else if !(0..=10_000).contains(&distance_km) {
                InvalidDistance
            } else if capacity_units <= 0 {
                InvalidCapacity
            } else if tariff_electricity_per_unit < 0 {
                InvalidTariff
            } else {
                HashRoute { normalized_kind }
            }
        }
        Input::PagedRow {
            route_id,
            outer_key,
            ..
        } if outer_key == route_id => Duplicate,
        Input::HotRow { requested, stored }
        | Input::PagedRow {
            requested, stored, ..
        } => {
            if stored == requested {
                Duplicate
            } else {
                NextRow
            }
        }
        Input::HotKeyLookup { exists: true } => Duplicate,
        Input::HotKeyLookup { exists: false } | Input::PagedExhausted => {
            Register { available: true }
        }
        Input::SetLogisticsRouteAvailability { .. } => LookupRoute,
        Input::AvailabilityLookup { exists: false } => MissingRoute,
        Input::AvailabilityLookup { exists: true } => ReadOwner,
        Input::Owner {
            requester_agent_id,
            owner_agent_id,
            available,
        } => {
            if requester_agent_id != owner_agent_id {
                RequiresOwner
            } else {
                // An unchanged flag still produces an availability event.
                ChangeAvailability { available }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input::*, Priority, RouteTuple, decide};

    fn tuple() -> RouteTuple {
        RouteTuple {
            from_ledger: "site:source".into(),
            to_ledger: "site:target".into(),
            kind: "ore".into(),
            distance_km: 100,
            priority: Priority::Standard,
        }
    }

    #[test]
    fn requester_precedes_endpoint_work_and_kind_reservation() {
        let register = |requester_exists| decide(RegisterLogisticsRoute { requester_exists });
        assert_eq!(register(false), MissingAgent);
        assert_eq!(register(true), ReadEndpoints);
        let check = |to: &str| {
            decide(Endpoints {
                from_ledger: "site:a".into(),
                to_ledger: to.into(),
            })
        };
        assert_eq!(check("site:a"), SameLedger);
        assert_eq!(check("agent:a"), ReserveKind);
        assert_eq!(check("site:a "), ReserveKind);
    }

    #[test]
    fn trim_and_ascii_fold_then_check_distance_capacity_and_tariff() {
        let terms = |kind: &str, distance_km, capacity_units, tariff_electricity_per_unit| {
            decide(Terms {
                raw_kind: kind.into(),
                distance_km,
                capacity_units,
                tariff_electricity_per_unit,
            })
        };
        assert_eq!(terms("  ", -1, 0, -1), EmptyKind);
        assert_eq!(terms("ore", -1, 0, -1), InvalidDistance);
        assert_eq!(terms("ore", 10_001, 1, 0), InvalidDistance);
        assert_eq!(terms("ore", 0, 0, -1), InvalidCapacity);
        assert_eq!(terms("ore", 0, 1, -1), InvalidTariff);
        for km in [0, 10_000] {
            let normalized_kind = "Äore  fe".into();
            assert_eq!(
                terms("\u{3000}ÄORE  Fe ", km, i64::MAX, i64::MAX),
                HashRoute { normalized_kind }
            );
        }
    }

    #[test]
    fn hot_scans_exact_values_then_checks_the_outer_key() {
        let visit = |stored| {
            decide(HotRow {
                requested: tuple(),
                stored,
            })
        };
        assert_eq!(visit(tuple()), Duplicate);
        let mut stored = tuple();
        stored.kind = " Ore ".into();
        assert_eq!(visit(stored), NextRow);
        let mut stored = tuple();
        stored.priority = Priority::Urgent;
        assert_eq!(visit(stored), NextRow);
        assert_eq!(decide(HotKeyLookup { exists: true }), Duplicate);
        let registered = Register { available: true };
        assert_eq!(decide(HotKeyLookup { exists: false }), registered);
    }

    #[test]
    fn paged_rejects_either_key_or_tuple_in_base_or_new_rows() {
        let visit = |key: &str, stored| {
            decide(PagedRow {
                route_id: "computed".into(),
                outer_key: key.into(),
                requested: tuple(),
                stored,
            })
        };
        let mut different = tuple();
        different.distance_km += 1;
        assert_eq!(visit("legacy", different.clone()), NextRow);
        assert_eq!(visit("computed", different), Duplicate);
        assert_eq!(visit("legacy", tuple()), Duplicate);
        assert_eq!(decide(PagedExhausted), Register { available: true });
    }

    #[test]
    fn availability_uses_the_exact_owner_and_preserves_both_flags() {
        let toggle = |exists| {
            decide(SetLogisticsRouteAvailability {
                requester_exists: exists,
            })
        };
        assert_eq!(toggle(false), MissingAgent);
        assert_eq!(toggle(true), LookupRoute);
        assert_eq!(decide(AvailabilityLookup { exists: false }), MissingRoute);
        assert_eq!(decide(AvailabilityLookup { exists: true }), ReadOwner);
        let check = |owner: &str, available| {
            decide(Owner {
                requester_agent_id: "A".into(),
                owner_agent_id: owner.into(),
                available,
            })
        };
        assert_eq!(check("A ", true), RequiresOwner);
        assert_eq!(check("a", false), RequiresOwner);
        for available in [false, true] {
            assert_eq!(check("A", available), ChangeAvailability { available });
        }
    }
}
