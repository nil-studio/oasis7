//! Bind each step to the same paid snapshot, mode, row and prior result.
//! Host keeps exact BTree key order, typed injective ID handles, scratch,
//! original World balance fallback, diagnostics, conservation and writes.
//! Only the container check treats a registry decode error as unbounded.
//! Never convert a failed transport, budget or page read to absence.
//!
//! Reduce products then byproducts into a plan, then pending and applicable
//! held rows into a separate reserve. Pending uses the embedded job ID.
//! For each map use the original key even when testing trimmed blankness.
//! ScanTracked unions spec, reserve, plan and Track keys. Count each once.
//! Then check planned keys in order, reading balances again only for capped
//! rows. Only after all pass, Slots may request a fresh ordered Find scan.
//! Stop on the first blocker. Bind its key, factory and ledger at the host.
//!
//! Share Settled and Tag with projection and subsurface occupancy. For these
//! literal probes only, material over 16 bytes or a tag over 9 may use "".
//! Restart a tag scan on probe change. Null means exhausted. Subsurface
//! may reuse the schedule reserve scan but keeps its own registry error,
//! occupied set and partial delivery. Preserve existing Paged refusals.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Mode {
    Schedule {},
    Complete { job: u64 },
    Release {},
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Probe {
    Miner,
    Assembler,
    Smelter,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Amounts {
    settled: i64,
    reserved: u64,
    planned: u64,
}

impl Amounts {
    fn total(self) -> u64 {
        (self.settled.max(0) as u64)
            .saturating_add(self.reserved)
            .saturating_add(self.planned)
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Registry {
        decoded: bool,
    },
    Spec {
        found: bool,
    },
    Factory {
        found: bool,
    },
    Stack {
        planned: bool,
        amount: i64,
        blank: bool,
    },
    Add {
        prior: u64,
        units: u64,
    },
    Plans {
        empty: bool,
    },
    Pending {
        mode: Mode,
        job: u64,
    },
    PendingEnd {
        mode: Mode,
    },
    Source {
        factory: u64,
        output: u64,
        row_factory: u64,
        row_output: u64,
    },
    Settled {
        amount: i64,
        explicit: bool,
        input: u64,
        output: u64,
        material: String,
    },
    Tag {
        probe: Probe,
        #[serde(deserialize_with = "Option::deserialize")]
        value: Option<String>,
    },
    Count {
        distinct: u64,
        amounts: Amounts,
    },
    Capacity {
        #[serde(deserialize_with = "Option::deserialize")]
        limit: Option<u64>,
    },
    Check {
        key: u64,
        amounts: Amounts,
        limit: u64,
        distinct: u64,
        slots: u8,
    },
    Slots {
        distinct: u64,
        slots: u8,
    },
    Find {
        key: u64,
        first: u64,
        last: bool,
        settled: i64,
        reserved: u64,
    },
    Blocker {
        key: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        planned: Option<u64>,
        #[serde(deserialize_with = "Option::deserialize")]
        limit: Option<u64>,
        distinct: u64,
        slots: u8,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Fits,
    ReadSpec,
    ReadFactory,
    ScanPlan,
    Skip,
    ReadAggregate {
        units: u64,
    },
    Store {
        total: u64,
    },
    ScanPending,
    ReadSource,
    ScanStacks,
    ScanHeld,
    ScanTracked,
    Track,
    ReadTag {
        probe: Probe,
    },
    Counted {
        distinct: u64,
    },
    ReadAmounts {
        limit: u64,
    },
    SeekNew,
    ReadBlocker {
        key: u64,
    },
    Full {
        blocking_kind: u64,
        current_output: u64,
        in_flight_reserved_output: u64,
        planned_output: u64,
        capacity_limit: u64,
        shortfall_capacity: u64,
        distinct_slots_used: u8,
        max_distinct_slots: u8,
        slot_limit_exceeded: bool,
    },
}

fn settled(material: &str, shared: bool) -> Decision {
    use self::Decision::*;
    // All byproducts, including padded names and *_scrap, fall through to Track.
    match material {
        "structural_frame" | "heat_coil" | "refractory_brick" | "circuit_board" | "servo_motor"
            if shared =>
        {
            Skip
        }
        "iron_ore" | "copper_ore" | "silicate_ore" | "carbon_fuel" => ReadTag {
            probe: Probe::Miner,
        },
        "iron_ingot" | "copper_wire" | "polymer_resin" | "alloy_plate" if shared => ReadTag {
            probe: Probe::Assembler,
        },
        _ => Track,
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    use self::Probe::*;

    match input {
        I::Registry { decoded: true } => ReadSpec,
        I::Spec { found: true } => ReadFactory,
        I::Factory { found: true } => ScanPlan,
        I::Plans { empty: false } => ScanPending,
        I::Registry { .. } | I::Spec { .. } | I::Factory { .. } | I::Plans { .. } => Fits,
        I::Stack {
            planned,
            amount,
            blank,
        } => {
            if amount > 0 && !(planned && blank) {
                ReadAggregate {
                    units: amount as u64,
                }
            } else {
                Skip
            }
        }
        I::Add { prior, units } => Store {
            total: prior.saturating_add(units),
        },
        I::Pending {
            mode: Mode::Complete { job: exclude },
            job,
        } if exclude == job => Skip,
        I::Pending { .. } => ReadSource,
        I::PendingEnd {
            mode: Mode::Release {},
        } => ScanTracked,
        I::PendingEnd { .. } => ScanHeld,
        I::Source {
            factory,
            output,
            row_factory,
            row_output,
        } => {
            if factory == row_factory || output == row_output {
                ScanStacks
            } else {
                Skip
            }
        }
        I::Settled { amount, .. } if amount <= 0 => Skip,
        I::Settled { explicit: true, .. } => Track,
        I::Settled {
            input,
            output,
            material,
            ..
        } => settled(&material, input == output),
        I::Tag { probe, value } => match (probe, value.as_deref()) {
            (Miner, Some("miner")) | (Smelter, Some("smelter")) | (Assembler, None) => Track,
            (Assembler, Some("assembler")) => ReadTag { probe: Smelter },
            (_, None) => Skip,
            _ => ReadTag { probe },
        },
        I::Count { distinct, amounts } => Counted {
            distinct: distinct.saturating_add(u64::from(amounts.total() > 0)),
        },
        I::Capacity { limit: Some(limit) } => ReadAmounts { limit },
        I::Capacity { limit: None } => Skip,
        I::Check {
            key,
            amounts,
            limit,
            distinct,
            slots,
        } => {
            let total = amounts.total();
            if total <= limit {
                return Skip;
            }
            Full {
                blocking_kind: key,
                current_output: amounts.settled.max(0) as u64,
                in_flight_reserved_output: amounts.reserved,
                planned_output: amounts.planned,
                capacity_limit: limit,
                shortfall_capacity: total - limit,
                distinct_slots_used: u8::try_from(distinct).unwrap_or(u8::MAX),
                max_distinct_slots: slots,
                slot_limit_exceeded: false,
            }
        }
        I::Slots { distinct, slots } if distinct > u64::from(slots) => SeekNew,
        I::Slots { .. } => Fits,
        I::Find {
            key,
            first,
            last,
            settled,
            reserved,
        } => {
            if settled <= 0 && reserved == 0 {
                ReadBlocker { key }
            } else if last {
                ReadBlocker { key: first }
            } else {
                Skip
            }
        }
        I::Blocker {
            key,
            planned,
            limit,
            distinct,
            slots,
        } => Full {
            blocking_kind: key,
            current_output: 0,
            in_flight_reserved_output: 0,
            planned_output: planned.unwrap_or(1),
            capacity_limit: limit.unwrap_or(0),
            shortfall_capacity: planned.unwrap_or(1).max(1),
            distinct_slots_used: u8::try_from(distinct).unwrap_or(u8::MAX),
            max_distinct_slots: slots,
            slot_limit_exceeded: true,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::Input as I;
    use super::Probe::*;
    use super::*;
    use serde_json::json;

    #[test]
    fn legacy_and_empty_plans_stop_before_pending() {
        assert_eq!(decide(I::Registry { decoded: false }), Fits);
        assert_eq!(decide(I::Spec { found: false }), Fits);
        assert_eq!(decide(I::Factory { found: false }), Fits);
        assert_eq!(decide(I::Plans { empty: true }), Fits);
        assert_eq!(decide(I::Plans { empty: false }), ScanPending);
    }

    #[test]
    fn only_plans_filter_blank_stacks() {
        let stack = |planned, amount| {
            decide(I::Stack {
                planned,
                amount,
                blank: true,
            })
        };
        assert_eq!(stack(true, 2), Skip);
        assert_eq!(stack(false, 0), Skip);
        assert_eq!(stack(false, 2), ReadAggregate { units: 2 });
        let prior = u64::MAX - 1;
        let sum = decide(I::Add { prior, units: 2 });
        assert_eq!(sum, Store { total: u64::MAX });
    }

    #[test]
    fn completion_excludes_self_and_release_skips_all_held() {
        let mode = Mode::Complete { job: 9 };
        assert_eq!(decide(I::Pending { mode, job: 9 }), Skip);
        assert_eq!(decide(I::Pending { mode, job: 8 }), ReadSource);
        assert_eq!(decide(I::PendingEnd { mode }), ScanHeld);
        let mode = Mode::Release {};
        assert_eq!(decide(I::Pending { mode, job: 9 }), ReadSource);
        assert_eq!(decide(I::PendingEnd { mode }), ScanTracked);
    }

    #[test]
    fn reserve_for_either_factory_or_ledger_match() {
        let source = |row_factory, row_output| {
            decide(I::Source {
                factory: 1,
                output: 2,
                row_factory,
                row_output,
            })
        };
        assert_eq!(source(1, 3), ScanStacks);
        assert_eq!(source(3, 2), ScanStacks);
        assert_eq!(source(2, 1), Skip);
    }

    #[test]
    fn raw_shared_materials_and_explicit_overrides() {
        let classify = |material: &str, output, explicit, amount| {
            decide(I::Settled {
                amount,
                explicit,
                input: 1,
                output,
                material: material.into(),
            })
        };
        assert_eq!(classify("heat_coil", 1, false, 1), Skip);
        assert_eq!(classify("heat_coil", 2, false, 1), Track);
        assert_eq!(classify("heat_coil", 1, true, 1), Track);
        assert_eq!(classify("heat_coil", 1, true, 0), Skip);
        assert_eq!(classify(" iron_ore", 1, false, 1), Track);
        assert_eq!(classify("ore_scrap ", 1, false, 1), Track);
        let ore = classify("iron_ore", 2, false, 1);
        assert_eq!(ore, ReadTag { probe: Miner });
        let ingot = classify("iron_ingot", 1, false, 1);
        assert_eq!(ingot, ReadTag { probe: Assembler });
    }

    #[test]
    fn restart_tag_search_for_smelter_after_assembler() {
        let tag = |probe, text: Option<&str>| {
            decide(I::Tag {
                probe,
                value: text.map(String::from),
            })
        };
        assert_eq!(tag(Miner, Some(" miner")), ReadTag { probe: Miner });
        assert_eq!(tag(Miner, None), Skip);
        assert_eq!(tag(Miner, Some("miner")), Track);
        assert_eq!(tag(Assembler, None), Track);
        let next = tag(Assembler, Some("assembler"));
        assert_eq!(next, ReadTag { probe: Smelter });
        assert_eq!(tag(Smelter, None), Skip);
        assert_eq!(tag(Smelter, Some("smelter")), Track);
    }

    #[test]
    fn count_stays_wide_until_diagnostics() {
        let count = |reserved| {
            let amounts = Amounts {
                settled: -1,
                reserved,
                planned: 0,
            };
            let distinct = 255;
            decide(I::Count { distinct, amounts })
        };
        assert_eq!(count(0), Counted { distinct: 255 });
        assert_eq!(count(1), Counted { distinct: 256 });
        let slots = 255;
        let check = |distinct| decide(I::Slots { distinct, slots });
        assert_eq!(check(255), Fits);
        assert_eq!(check(256), SeekNew);
    }

    #[test]
    fn per_kind_overflow_precedes_slot_failure() {
        let check = |limit| {
            decide(I::Check {
                key: 17,
                amounts: Amounts {
                    settled: -3,
                    reserved: u64::MAX,
                    planned: 2,
                },
                limit,
                distinct: 256,
                slots: 1,
            })
        };
        assert_eq!(decide(I::Capacity { limit: None }), Skip);
        assert_eq!(check(u64::MAX), Skip);
        assert_eq!(
            check(u64::MAX - 1),
            Full {
                blocking_kind: 17,
                current_output: 0,
                in_flight_reserved_output: u64::MAX,
                planned_output: 2,
                capacity_limit: u64::MAX - 1,
                shortfall_capacity: 1,
                distinct_slots_used: 255,
                max_distinct_slots: 1,
                slot_limit_exceeded: false,
            }
        );
    }

    #[test]
    fn prefer_new_slot_then_fallback_to_first_key() {
        let find = |settled, reserved, last| {
            decide(I::Find {
                key: 1,
                first: 9,
                last,
                settled,
                reserved,
            })
        };
        assert_eq!(find(0, 1, false), Skip);
        assert_eq!(find(-2, 0, true), ReadBlocker { key: 1 });
        assert_eq!(find(3, 0, true), ReadBlocker { key: 9 });
    }

    #[test]
    fn slot_fallback_has_zero_stock_and_requires_explicit_limit_fact() {
        let mut action = json!({
            "kind":"blocker","key":9,"planned":3,"distinct":4,"slots":2
        });
        assert!(serde_json::from_value::<I>(action.clone()).is_err());
        action["limit"] = serde_json::Value::Null;
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let decision = decide(serde_cbor::from_slice(&bytes).unwrap());
        assert_eq!(
            serde_json::to_value(decision).unwrap(),
            json!({
                "kind":"full","blocking_kind":9,"current_output":0,
                "in_flight_reserved_output":0,"planned_output":3,"capacity_limit":0,
                "shortfall_capacity":3,"distinct_slots_used":4,
                "max_distinct_slots":2,"slot_limit_exceeded":true
            })
        );
        action["approved"] = true.into();
        assert!(serde_json::from_value::<I>(action).is_err());
    }
}
