//! Private assessment on one frozen, metered view. Bind cursors, clocks,
//! counts and lookups to that view. Keys are injective handles for exact
//! untrimmed strings in a shared equality space, including the empty string.
//! The host retains read permissions, identity, nonce and publication.
//!
//! Normal assessments start at Registry with the caller's assessment tick
//! and base TTL. Forecast starts before the clock and registry. In radius,
//! skip both reads. Outside it, use Current with the original world time.
//! A survey enters Current only on industrial.subsurface_reveal ReadFreshness
//! after checking the slot, revelation and trigger. Return the view's
//! hazard_forecast_eligible to Survey. Do not use the freshness flag or
//! base radius as a substitute. The public mask never enters this scan.
//!
//! Registry.decoded describes the native decode result. Missing or empty
//! bytes decode to an empty registry. A corrupt registry contributes zero
//! here only. Abort on metering, storage or guest failures. Visit every
//! mounted_slots value in map order, even after a match. Use the same slot
//! shape as agent.capability_mount. A null slot denotes exhaustion.
//! Carry Next.count unchanged. ReadTime requests the final clock for Finish.
//!
//! Only ReadSite or ReadFactory requests an extra lookup. Pass null for a
//! missing row, never for a failed read. For a factory use site_location_id
//! from that exact factory, without joining the site authority table. Keep
//! slot owner, inventory, commission time and post-reveal wear out of this
//! predicate. Wear uses a different, first-owner match after settlement.
//!
//! Finish uses the original assessment inputs and the current world time.
//! Reattach observer and scope verbatim. Outside base radius the forecast
//! helper consumes hazard_forecast_eligible even though no view is published.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Clone, Copy, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Item {
    LogisticsDrone,
    SensorPack,
    ModuleRack,
    FactoryCore,
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Active,
    Retired,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Class {
    Agent,
    Site,
    Factory,
    LogisticsRoute,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    class: Class,
    id: Key,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slot {
    item: Item,
    status: Status,
    remaining_service_units: u32,
    target: Target,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Authority {
    active: bool,
    location: Key,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Factory {
    site: Key,
    #[serde(deserialize_with = "Option::deserialize")]
    site_location: Option<Key>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Forecast {
        within_base_radius: bool,
    },
    Current {
        now: u64,
    },
    Registry {
        decoded: bool,
    },
    Slot {
        observer: Key,
        scope: Key,
        count: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Slot>,
    },
    Site {
        scope: Key,
        count: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Authority>,
    },
    Factory {
        scope: Key,
        count: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Factory>,
    },
    Finish {
        count: u64,
        assessed_tick: u64,
        base_ttl_ticks: u64,
        now: u64,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidStep,
    WithinBaseRadius,
    ReadClock,
    ReadRegistry {
        assessed_tick: u64,
        base_ttl_ticks: u64,
    },
    Next {
        count: u64,
    },
    ReadSite {
        id: Key,
        scope: Key,
        count: u64,
    },
    ReadFactory {
        id: Key,
        scope: Key,
        count: u64,
    },
    ReadTime {
        count: u64,
    },
    Freshness {
        assessed_tick: u64,
        base_ttl_ticks: u64,
        sensor_bonus_ttl_ticks: u64,
        fresh_until_tick: u64,
        is_fresh_at_current_tick: bool,
        active_sensor_pack_slots: u64,
        hazard_forecast_eligible: bool,
    },
}

fn next(count: u64, matched: bool) -> Decision {
    // A count larger than the number of addressable slots is not a cursor.
    match count.checked_add(u64::from(matched)) {
        Some(count) => Decision::Next { count },
        None => Decision::InvalidStep,
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Forecast {
            within_base_radius: true,
        } => WithinBaseRadius,
        I::Forecast {
            within_base_radius: false,
        } => ReadClock,
        I::Current { now } => ReadRegistry {
            assessed_tick: now,
            base_ttl_ticks: 0,
        },
        I::Registry { decoded: false } => ReadTime { count: 0 },
        I::Registry { decoded: true } => Next { count: 0 },
        I::Slot {
            observer,
            scope,
            count,
            row,
        } => {
            let Some(slot) = row else {
                return ReadTime { count };
            };
            if slot.item != Item::SensorPack
                || slot.status != Status::Active
                || slot.remaining_service_units == 0
            {
                return Next { count };
            }
            let Target { class, id } = slot.target;
            match class {
                Class::Agent => next(count, id == observer),
                Class::LogisticsRoute => Next { count },
                Class::Site | Class::Factory if id == scope => next(count, true),
                Class::Site => ReadSite { id, scope, count },
                Class::Factory => ReadFactory { id, scope, count },
            }
        }
        I::Site { scope, count, row } => {
            let matched = row.is_some_and(|r| r.active && r.location == scope);
            next(count, matched)
        }
        I::Factory { scope, count, row } => {
            let matched = row.is_some_and(|r| r.site == scope || r.site_location == Some(scope));
            next(count, matched)
        }
        I::Finish {
            count,
            assessed_tick,
            base_ttl_ticks,
            now,
        } => {
            let eligible = count > 0;
            let bonus = if eligible { 24 } else { 0 };
            let until = assessed_tick
                .saturating_add(base_ttl_ticks)
                .saturating_add(bonus);
            Freshness {
                assessed_tick,
                base_ttl_ticks,
                sensor_bonus_ttl_ticks: bonus,
                fresh_until_tick: until,
                is_fresh_at_current_tick: now <= until,
                active_sensor_pack_slots: count,
                hazard_forecast_eligible: eligible,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::{
        Authority, Class, Decision, Factory, Input as I, Item, Slot, Status, Target, decide,
    };
    use serde_json::json;

    fn pack(class: Class, id: u64) -> Slot {
        Slot {
            item: Item::SensorPack,
            status: Status::Active,
            remaining_service_units: 1,
            target: Target { class, id },
        }
    }

    fn visit(count: u64, row: Option<Slot>) -> Decision {
        decide(I::Slot {
            observer: 1,
            scope: 2,
            count,
            row,
        })
    }

    #[test]
    fn reject_impossible_count_before_a_matching_increment() {
        let result = visit(u64::MAX, Some(pack(Class::Agent, 1)));
        assert_eq!(result, InvalidStep);
    }

    fn finish(count: u64, assessed_tick: u64, base_ttl_ticks: u64, now: u64) -> Decision {
        decide(I::Finish {
            count,
            assessed_tick,
            base_ttl_ticks,
            now,
        })
    }

    #[test]
    fn forecast_short_circuits_before_clock_or_registry() {
        let start = |within_base_radius| decide(I::Forecast { within_base_radius });
        assert_eq!(start(true), WithinBaseRadius);
        assert_eq!(start(false), ReadClock);
        assert_eq!(
            decide(I::Current { now: 42 }),
            ReadRegistry {
                assessed_tick: 42,
                base_ttl_ticks: 0,
            }
        );
    }

    #[test]
    fn corrupt_registry_and_empty_map_both_contribute_zero() {
        let decoded = |decoded| decide(I::Registry { decoded });
        assert_eq!(decoded(true), Next { count: 0 });
        assert_eq!(decoded(false), visit(0, None));
        assert_eq!(visit(0, None), ReadTime { count: 0 });
        assert_eq!(
            finish(0, 9, 0, 9),
            Freshness {
                assessed_tick: 9,
                base_ttl_ticks: 0,
                sensor_bonus_ttl_ticks: 0,
                fresh_until_tick: 9,
                is_fresh_at_current_tick: true,
                active_sensor_pack_slots: 0,
                hazard_forecast_eligible: false,
            }
        );
    }

    #[test]
    fn inactive_empty_and_other_items_never_probe_lookups() {
        let mut row = pack(Class::Site, 3);
        let skip = Next { count: 4 };
        row.status = Status::Retired;
        assert_eq!(visit(4, Some(row)), skip);
        row.status = Status::Active;
        row.remaining_service_units = 0;
        assert_eq!(visit(4, Some(row)), skip);
        row.remaining_service_units = u32::MAX;
        for item in [Item::LogisticsDrone, Item::ModuleRack, Item::FactoryCore] {
            row.item = item;
            assert_eq!(visit(4, Some(row)), skip);
        }
    }

    #[test]
    fn agent_matches_observer_and_route_never_matches() {
        let probe = |class, id| visit(0, Some(pack(class, id)));
        assert_eq!(probe(Class::Agent, 1), Next { count: 1 });
        assert_eq!(probe(Class::Agent, 2), Next { count: 0 });
        assert_eq!(probe(Class::LogisticsRoute, 2), Next { count: 0 });
    }

    #[test]
    fn exact_targets_skip_lookup_and_scans_do_not_stop_on_hits() {
        let mut count = 0;
        for class in [Class::Site, Class::Factory, Class::Site] {
            let Next { count: seen } = visit(count, Some(pack(class, 2))) else {
                panic!("unexpected secondary read");
            };
            count = seen;
        }
        assert_eq!(visit(count, None), ReadTime { count: 3 });
    }

    #[test]
    fn indirect_site_requires_active_location_authority() {
        let id = 4;
        let scope = 2;
        let count = 1;
        let ask = visit(count, Some(pack(Class::Site, id)));
        assert_eq!(ask, ReadSite { id, scope, count });
        let probe = |row| decide(I::Site { scope, count, row });
        let row = |active, location| Some(Authority { active, location });
        assert_eq!(probe(None), Next { count });
        assert_eq!(probe(row(false, scope)), Next { count });
        assert_eq!(probe(row(true, id)), Next { count });
        assert_eq!(probe(row(true, scope)), Next { count: 2 });
    }

    #[test]
    fn factory_uses_its_site_or_stored_location_without_an_authority_read() {
        let id = 3;
        let scope = 2;
        let count = 0;
        let ask = visit(count, Some(pack(Class::Factory, id)));
        assert_eq!(ask, ReadFactory { id, scope, count });
        let probe = |row| decide(I::Factory { scope, count, row });
        let row = |site, site_location| Some(Factory { site, site_location });
        assert_eq!(probe(None), Next { count });
        assert_eq!(probe(row(id, None)), Next { count });
        assert_eq!(probe(row(scope, None)), Next { count: 1 });
        assert_eq!(probe(row(id, Some(scope))), Next { count: 1 });
        assert_eq!(probe(row(scope, Some(scope))), Next { count: 1 });
    }

    #[test]
    fn bonus_applies_once_and_expired_views_still_report_eligibility() {
        for (now, fresh) in [(46, true), (47, false)] {
            assert_eq!(
                finish(3, 10, 12, now),
                Freshness {
                    assessed_tick: 10,
                    base_ttl_ticks: 12,
                    sensor_bonus_ttl_ticks: 24,
                    fresh_until_tick: 46,
                    is_fresh_at_current_tick: fresh,
                    active_sensor_pack_slots: 3,
                    hazard_forecast_eligible: true,
                }
            );
        }
    }

    #[test]
    fn both_deadline_additions_saturate() {
        for (base, count) in [(8, 0), (1, 1)] {
            let result = finish(count, u64::MAX - 2, base, u64::MAX);
            let value = serde_json::to_value(result).unwrap();
            assert_eq!(value["fresh_until_tick"], u64::MAX);
            assert_eq!(value["is_fresh_at_current_tick"], true);
        }
    }

    #[test]
    fn a_missing_slot_field_is_not_exhaustion() {
        let mut action = json!({"kind":"slot","observer":1,"scope":2,"count":3});
        assert!(serde_json::from_value::<I>(action.clone()).is_err());
        action["row"] = json!(null);
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let actual = decide(serde_cbor::from_slice(&bytes).unwrap());
        assert_eq!(actual, ReadTime { count: 3 });
        action["owner"] = json!(1);
        assert!(serde_json::from_value::<I>(action).is_err());
    }
}
