//! Private factory capacity. The host binds a paid view, row order,
//! exact factory handles and every intermediate result. Failed reads
//! abort. Null rows certify exhaustion; absence is never a transport error.
//!
//! Direct queries read the factory first. Pass its recipe_slots to Base,
//! or null if missing. A caller with a preloaded factory passes its actual
//! base, including the Paged overlay. Read module state and rack records
//! at the original base-state read point, not from the factory overlay.
//! Presence checks the M4 state key before decoding. Only the registry's
//! own native decode failure is represented by decoded=false. Iterate
//! mounted_slots.values() in order until the first live factory rack.
//! Use exact ModuleRack kind, Active status, remaining_service_units,
//! and the Factory target id (null for any other target).
//!
//! The Hot action guard starts after the alliance checks. Use Gate only here;
//! quotes, job starts and order confirmation use the effective slots alone.
//! Order scans world_rules.agent_orders (empty for missing world_rules).
//! Preserve the original count cast to u32. Then scan pending_recipe_jobs,
//! even when no slots are reserved. Use the same factory in both scans.
//! Only ReadFactory enters GuardFactory. On ReadBase, follow Base through
//! Effective, then pass that output intact to Check. A pass continues to
//! industrial registration and the remaining native guards. The host keeps
//! permissions, paid reads, denial events and atomic publication.
//!
//! Paged recipe events start at PagedOrder, after qualifying the overlay
//! and charging for its entries. Scan retained orders then staged recovery
//! rows, charging each id comparison. ReadLatest alone requests the paid
//! lookup by the current key. Use distinct row handles for distinct object
//! addresses, even for byte-identical records. Never use a digest for this.
//! Paged counts use the host usize domain without the Hot u32 cast. Only
//! ReadPending enters Pending with jobs=0. Visit staged jobs then base,
//! paying for the row and terminated lookup before each Pending call.
//! Recycle instead forwards Reservation to industrial.factory_service
//! without looking at jobs or computing effective slots. For recipes read the
//! current factory (GuardFactory), resolve effective slots and run PagedCheck.
//! Never reuse an effective value across snapshots or admission points.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slot {
    rack: bool,
    active: bool,
    remaining: u32,
    #[serde(deserialize_with = "Option::deserialize")]
    factory: Option<u64>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    ScheduleRecipe,
    ScheduleRecipeWithModule,
    RecycleFactory,
    Other,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Reserved,
    Producing,
    ProductionBlocked,
    Other,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Order {
    factory: u64,
    phase: Phase,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ResultRow {
    Effective { slots: u16 },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Base {
        #[serde(deserialize_with = "Option::deserialize")]
        base: Option<u16>,
    },
    Presence {
        base: u16,
        present: bool,
    },
    Registry {
        base: u16,
        decoded: bool,
    },
    Slot {
        base: u16,
        factory: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Slot>,
    },
    PagedOrder {
        recycle: bool,
        factory: u64,
        reserved: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Order>,
    },
    Latest {
        reserved: u64,
        current: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        latest: Option<u64>,
    },
    Pending {
        factory: u64,
        jobs: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<(u64, bool)>,
    },
    PagedCheck {
        jobs: u64,
        reserved: u64,
        result: ResultRow,
    },
    Gate {
        action: Action,
    },
    Order {
        factory: u64,
        reserved: u32,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Order>,
    },
    Job {
        action: Action,
        factory: u64,
        reserved: u32,
        jobs: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row_factory: Option<u64>,
    },
    GuardFactory {
        #[serde(deserialize_with = "Option::deserialize")]
        base: Option<u16>,
    },
    Check {
        jobs: u64,
        reserved: u32,
        result: ResultRow,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Effective { slots: u16 },
    ReadPagedOrder { reserved: u64 },
    ReadLatest { reserved: u64 },
    Reservation { reserved: bool },
    ReadPending { reserved: u64 },
    NextPending { jobs: u64 },
    ReadPagedFactory { jobs: u64 },
    ReadPresence,
    DecodeRegistry,
    ReadSlot,
    ReadOrder { reserved: u32 },
    ReadJob { reserved: u32, jobs: u64 },
    ReadFactory,
    ReadBase { base: u16 },
    Pass,
    Denied { reason: &'static str },
    InvalidStep,
}

fn relevant(order: Order, factory: u64) -> bool {
    order.factory == factory
        && matches!(
            order.phase,
            Phase::Reserved | Phase::Producing | Phase::ProductionBlocked
        )
}

fn deny() -> Decision {
    Decision::Denied {
        reason: "factory_capacity_reserved_by_agent_order",
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Base {
            base: None | Some(0),
        } => Effective { slots: 0 },
        I::Base { .. } => ReadPresence,
        I::Presence { base: 0, .. } | I::Registry { base: 0, .. } | I::Slot { base: 0, .. } => {
            InvalidStep
        }
        I::Presence { present: true, .. } => DecodeRegistry,
        I::Presence { base, .. } => Effective { slots: base },
        I::Registry { decoded: true, .. } => ReadSlot,
        I::Registry { base, .. } => Effective { slots: base },
        I::Slot { base, factory, row } => match row {
            Some(slot) => {
                let live = slot.rack && slot.active && slot.remaining > 0;
                if live && slot.factory == Some(factory) {
                    Effective { slots: base.max(2) }
                } else {
                    ReadSlot
                }
            }
            None => Effective { slots: base },
        },
        I::PagedOrder {
            recycle,
            factory,
            reserved,
            row,
        } => match row {
            None if recycle => Reservation {
                reserved: reserved != 0,
            },
            None if reserved == 0 => Pass,
            None => ReadPending { reserved },
            Some(order) => {
                if relevant(order, factory) {
                    ReadLatest { reserved }
                } else {
                    ReadPagedOrder { reserved }
                }
            }
        },
        I::Latest {
            reserved,
            current,
            latest,
        } => match reserved.checked_add(u64::from(latest == Some(current))) {
            Some(reserved) => ReadPagedOrder { reserved },
            None => InvalidStep,
        },
        I::Pending { factory, jobs, row } => match row {
            None => ReadPagedFactory { jobs },
            Some((_, true)) => NextPending { jobs },
            Some((id, false)) => match jobs.checked_add(u64::from(id == factory)) {
                Some(jobs) => NextPending { jobs },
                None => InvalidStep,
            },
        },
        I::PagedCheck {
            jobs,
            reserved,
            result: ResultRow::Effective { slots },
        } => {
            if reserved == 0 {
                InvalidStep
            } else if jobs.saturating_add(reserved) >= u64::from(slots) {
                deny()
            } else {
                Pass
            }
        }
        I::Gate {
            action: Action::Other,
        } => Pass,
        I::Gate { .. } => ReadOrder { reserved: 0 },
        I::Order {
            factory,
            reserved,
            row,
        } => {
            let Some(order) = row else {
                return ReadJob { reserved, jobs: 0 };
            };
            let counted = relevant(order, factory);
            ReadOrder {
                reserved: reserved.wrapping_add(u32::from(counted)),
            }
        }
        I::Job {
            action,
            factory,
            reserved,
            jobs,
            row_factory,
        } => {
            if matches!(action, Action::Other) {
                return InvalidStep;
            }
            if let Some(id) = row_factory {
                let Some(jobs) = jobs.checked_add(u64::from(id == factory)) else {
                    return InvalidStep;
                };
                return ReadJob { reserved, jobs };
            }
            if reserved == 0 {
                Pass
            } else if matches!(action, Action::RecycleFactory) {
                deny()
            } else {
                ReadFactory
            }
        }
        I::GuardFactory { base: None } => deny(),
        I::GuardFactory { base: Some(base) } => ReadBase { base },
        I::Check {
            jobs,
            reserved,
            result: ResultRow::Effective { slots },
        } => match jobs.checked_add(u64::from(reserved)) {
            None => InvalidStep,
            Some(_) if reserved == 0 => InvalidStep,
            Some(used) if used >= u64::from(slots) => deny(),
            Some(_) => Pass,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::Action::*;
    use super::Decision::*;
    use super::{Decision, Input as I, ResultRow, decide, deny};
    use serde_json::{Value, json};

    fn ask(value: Value) -> Decision {
        decide(serde_json::from_value(value).unwrap())
    }

    fn slot(base: u16, row: Value) -> Decision {
        ask(json!({"kind":"slot","base":base,"factory":4,"row":row}))
    }

    #[test]
    fn missing_factory_and_zero_base_do_not_probe_the_registry() {
        for base in [None, Some(0)] {
            assert_eq!(decide(I::Base { base }), Effective { slots: 0 });
        }
        assert_eq!(decide(I::Base { base: Some(1) }), ReadPresence);
        assert_eq!(slot(0, Value::Null), InvalidStep);
    }

    #[test]
    fn missing_key_decode_failure_and_end_of_registry_preserve_base() {
        for base in [1, 2, u16::MAX] {
            let presence = |present| decide(I::Presence { base, present });
            let registry = |decoded| decide(I::Registry { base, decoded });
            assert_eq!(presence(true), DecodeRegistry);
            assert_eq!(registry(true), ReadSlot);
            assert_eq!(presence(false), Effective { slots: base });
            assert_eq!(registry(false), Effective { slots: base });
            assert_eq!(slot(base, Value::Null), Effective { slots: base });
        }
    }

    #[test]
    fn only_the_first_active_factory_rack_sets_a_floor_of_two() {
        let rack = json!({"rack":true,"active":true,"remaining":1,"factory":4});
        for (field, value) in [
            ("rack", json!(false)),
            ("active", json!(false)),
            ("remaining", json!(0)),
            ("factory", json!(5)),
            ("factory", Value::Null),
        ] {
            let mut row = rack.clone();
            row[field] = value;
            assert_eq!(slot(1, row), ReadSlot);
        }
        for (base, slots) in [(1, 2), (2, 2), (3, 3)] {
            assert_eq!(slot(base, rack.clone()), Effective { slots });
        }
    }

    #[test]
    fn preserve_the_reserved_count_cast_and_filter_exact_phases() {
        let probe = |factory, phase: &str| {
            ask(json!({
                "kind":"order","factory":4,"reserved":u32::MAX,
                "row":{"factory":factory,"phase":phase}
            }))
        };
        for phase in ["reserved", "producing", "production_blocked"] {
            assert_eq!(probe(4, phase), ReadOrder { reserved: 0 });
            assert_eq!(probe(5, phase), ReadOrder { reserved: u32::MAX });
        }
        assert_eq!(probe(4, "other"), ReadOrder { reserved: u32::MAX });
    }

    #[test]
    fn count_pending_even_when_the_order_scan_is_empty() {
        assert_eq!(decide(I::Gate { action: Other }), Pass);
        let first = ask(json!({"kind":"order","factory":4,"reserved":0,"row":null}));
        let row = |jobs, row_factory| {
            decide(I::Job {
                action: ScheduleRecipe,
                factory: 4,
                reserved: 0,
                jobs,
                row_factory,
            })
        };
        assert_eq!(first, ReadJob { reserved: 0, jobs: 0 });
        assert_eq!(row(0, Some(5)), first);
        assert_eq!(row(0, Some(4)), ReadJob { reserved: 0, jobs: 1 });
        assert_eq!(row(1, None), Pass);
        assert_eq!(row(u64::MAX, Some(4)), InvalidStep);
    }

    #[test]
    fn reserved_recycling_never_enters_the_factory_lookup() {
        let end = |action, reserved| {
            decide(I::Job {
                action,
                factory: 4,
                reserved,
                jobs: 0,
                row_factory: None,
            })
        };
        assert_eq!(end(RecycleFactory, 1), deny());
        assert_eq!(end(RecycleFactory, 0), Pass);
        for action in [ScheduleRecipe, ScheduleRecipeWithModule] {
            assert_eq!(end(action, 1), ReadFactory);
        }
        assert_eq!(decide(I::GuardFactory { base: None }), deny());
    }

    #[test]
    fn a_new_order_needs_strict_headroom_after_reservations() {
        let check = |jobs, reserved| {
            decide(I::Check {
                jobs,
                reserved,
                result: ResultRow::Effective { slots: 2 },
            })
        };
        assert_eq!(check(0, 1), Pass);
        assert_eq!(check(1, 1), deny());
        assert_eq!(check(0, 2), deny());
        assert_eq!(check(u64::MAX, 1), InvalidStep);
        assert_eq!(check(1, 0), InvalidStep);
    }

    #[test]
    fn paged_orders_only_probe_live_candidates_and_skip_empty_reservations() {
        let scan = |reserved, row| {
            ask(json!({
                "kind":"paged_order","recycle":false,"factory":4,"reserved":reserved,"row":row
            }))
        };
        assert_eq!(scan(0, Value::Null), Pass);
        let wrong = json!({"factory":5,"phase":"reserved"});
        let ended = json!({"factory":4,"phase":"other"});
        assert_eq!(scan(0, wrong), ReadPagedOrder { reserved: 0 });
        assert_eq!(scan(0, ended), ReadPagedOrder { reserved: 0 });
        let live = json!({"factory":4,"phase":"production_blocked"});
        assert_eq!(scan(0, live), ReadLatest { reserved: 0 });
        assert_eq!(scan(1, Value::Null), ReadPending { reserved: 1 });
    }

    #[test]
    fn paged_overlay_counts_only_the_exact_latest_row_without_narrowing() {
        let reserved = u64::from(u32::MAX);
        let lookup = |latest| {
            decide(I::Latest {
                reserved,
                current: 7,
                latest,
            })
        };
        assert_eq!(lookup(None), ReadPagedOrder { reserved });
        assert_eq!(lookup(Some(8)), ReadPagedOrder { reserved });
        let next = reserved + 1;
        assert_eq!(lookup(Some(7)), ReadPagedOrder { reserved: next });
    }

    #[test]
    fn paged_recycling_delegates_to_service_before_reading_jobs() {
        for reserved in [0, 1] {
            let result = ask(json!({
                "kind":"paged_order","recycle":true,"factory":4,"reserved":reserved,"row":null
            }));
            let expected = reserved != 0;
            assert_eq!(result, Reservation { reserved: expected });
        }
    }

    #[test]
    fn pending_ignores_terminated_and_unrelated_rows() {
        let probe = |row| {
            decide(I::Pending {
                factory: 4,
                jobs: 1,
                row,
            })
        };
        assert_eq!(probe(Some((4, true))), NextPending { jobs: 1 });
        assert_eq!(probe(Some((5, false))), NextPending { jobs: 1 });
        assert_eq!(probe(Some((4, false))), NextPending { jobs: 2 });
        assert_eq!(probe(None), ReadPagedFactory { jobs: 1 });
    }

    #[test]
    fn paged_check_saturates_at_full_width() {
        let check = |jobs| {
            decide(I::PagedCheck {
                jobs,
                reserved: 1,
                result: ResultRow::Effective { slots: 2 },
            })
        };
        assert_eq!(check(0), Pass);
        assert_eq!(check(1), deny());
        assert_eq!(check(u64::MAX), deny());
    }

    #[test]
    fn reject_truncated_cursors_and_non_effective_results() {
        for action in [
            json!({"kind":"slot","base":1,"factory":4}),
            json!({"kind":"check","jobs":0,"reserved":1,"result":{"kind":"read_slot"}}),
            json!({"kind":"base","base":65536}),
            json!({"kind":"base","base":1,"effective":2}),
        ] {
            assert!(serde_json::from_value::<I>(action).is_err());
        }
    }
}
