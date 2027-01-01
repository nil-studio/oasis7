//! Private discovery decisions for one ordered, metered site snapshot.
//! The host binds seed bytes to the exact version, seed, fragment and site
//! using the existing digest. Never use hidden terms for public previews.
//! On completion inspect the raw recipe then positive products in order.
//! Stop at the first mining match. Split long recipe IDs at scalar boundaries
//! with 13 scalars of overlap. Read the registry only at its original
//! point. Direct cycle updates allow zero and legacy slots. Journaled updates
//! skip zero before opening the registry and skip disabled rules before lookup.
//!
//! Read the slot before the trigger, then the exact factory and registry.
//! Propagate registry errors on settlement. With no container keep the
//! original bonus list, even zero rows. Otherwise use industrial.output_container
//! in Schedule mode for pending and held quantities, and Settled/Tag for
//! balances. Union positive reservations with tracked positive balances,
//! never with unused capacity keys. Read World with its legacy fallback.
//!
//! Walk bonuses in their stored order, using exact, untrimmed material keys.
//! Skip nonpositive rows before reading a balance. After balance, reservation
//! and extra, ask Room. HoldAll appends the original stack without a capacity
//! lookup. Only ReadCapacity permits a lookup and Split, with explicit null
//! for an unbounded kind. Apply each split to private
//! scratch before the next row. Keep both output lists in order. Only the
//! host checks credit overflow, conservation, buffer insertion, sensor wear,
//! identity and one-shot atomic publication. Abort on any failed paid read.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fragment {
    Metal,
    Silicate,
    Ice,
    Carbon,
    Composite,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Trigger {
    CumulativeMiningThreshold,
    SensorPackSurvey,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Seed {
        prefix: [u8; 4],
        fragment: Fragment,
    },
    Recipe {
        id: String,
    },
    Product {
        material: String,
        amount: i64,
    },
    Completion {
        accepted_batches: u32,
    },
    Start {
        journaled: bool,
        delta: u32,
    },
    Registry {
        journaled: bool,
        disabled: bool,
    },
    Cycle {
        #[serde(deserialize_with = "Option::deserialize")]
        prior: Option<u32>,
        delta: u32,
    },
    Slot {
        #[serde(deserialize_with = "Option::deserialize")]
        revealed: Option<bool>,
        trigger: Trigger,
    },
    Survey {
        eligible: bool,
    },
    Mining {
        settled: u32,
        threshold: u32,
    },
    Factory {
        site: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        factory_site: Option<u64>,
    },
    Container {
        configured: bool,
    },
    Bonus {
        amount: i64,
    },
    Room {
        occupied: bool,
        distinct: u64,
        slots: u8,
    },
    Split {
        amount: i64,
        balance: i64,
        reserved: u64,
        extra: u64,
        occupied: bool,
        distinct: u64,
        slots: u8,
        #[serde(deserialize_with = "Option::deserialize")]
        capacity: Option<u64>,
    },
    Mask {
        enabled: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        revealed: Option<bool>,
    },
    Summary {
        #[serde(deserialize_with = "Option::deserialize")]
        trigger: Option<Trigger>,
        #[serde(deserialize_with = "Option::deserialize")]
        tick: Option<u64>,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Seeded {
        threshold: u32,
        tier: &'static str,
        material: Option<&'static str>,
        amount: i64,
    },
    ReadProducts,
    ReadSite,
    Next,
    Increment {
        delta: u32,
    },
    ReadRegistry,
    ReadSlot,
    ReadBalance,
    HoldAll,
    ReadCapacity,
    StoreCycles {
        settled: u32,
    },
    NotConfigured,
    AlreadyRevealed,
    ReadFreshness,
    SensorRequired,
    ReadCycles,
    ThresholdNotMet,
    ReadFactory,
    MissingFactory,
    WrongSite,
    ReadContainer,
    DeliverOriginal,
    ScanReservations,
    Partition {
        delivered: u64,
        held: u64,
        extra: u64,
        occupy: bool,
    },
    LegacyNone,
    Hidden,
    ReadSummary,
    Show {
        trigger: Trigger,
        tick: u64,
    },
}

fn full(occupied: bool, distinct: u64, slots: u8) -> bool {
    !occupied && distinct >= u64::from(slots)
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Seed { prefix, fragment } => {
            let [tier, cycles, ore, salvage] = prefix;
            let threshold = 2 + u32::from(cycles % 5);
            let (tier, material, amount) = match tier % 5 {
                0 => ("decoy_empty", None, 0),
                4 => (
                    "ancient_salvage_cache",
                    Some("hardware_part"),
                    1 + i64::from(salvage % 3),
                ),
                _ => {
                    let key = match fragment {
                        Fragment::Metal => "iron_ore",
                        Fragment::Silicate => "silicate_ore",
                        Fragment::Ice => "water_ice_fuel",
                        Fragment::Carbon => "carbon_fuel",
                        Fragment::Composite => "copper_ore",
                    };
                    ("rich_ore_pocket", Some(key), 4 + i64::from(ore % 9))
                }
            };
            Seeded {
                threshold,
                tier,
                material,
                amount,
            }
        }
        I::Recipe { id } => {
            if id.contains("miner.extract_") {
                ReadSite
            } else {
                ReadProducts
            }
        }
        I::Product { material, amount } => match material.as_str() {
            "iron_ore" | "copper_ore" | "silicate_ore" | "carbon_fuel" | "water_ice_fuel"
            | "resin_precursor"
                if amount > 0 =>
            {
                ReadSite
            }
            _ => Next,
        },
        I::Completion { accepted_batches } => Increment {
            delta: accepted_batches.max(1),
        },
        I::Start {
            journaled: true,
            delta: 0,
        }
        | I::Registry {
            journaled: true,
            disabled: true,
        }
        | I::Cycle { prior: None, .. } => Next,
        I::Start { .. } => ReadRegistry,
        I::Registry { .. } => ReadSlot,
        I::Cycle {
            prior: Some(prior),
            delta,
        } => StoreCycles {
            settled: prior.saturating_add(delta),
        },
        I::Slot { revealed: None, .. } => NotConfigured,
        I::Slot {
            revealed: Some(true),
            ..
        } => AlreadyRevealed,
        I::Slot { trigger, .. } => match trigger {
            Trigger::SensorPackSurvey => ReadFreshness,
            Trigger::CumulativeMiningThreshold => ReadCycles,
        },
        I::Survey { eligible: false } => SensorRequired,
        I::Mining { settled, threshold } if settled < threshold => ThresholdNotMet,
        I::Survey { .. } | I::Mining { .. } => ReadFactory,
        I::Factory { site, factory_site } => match factory_site {
            None => MissingFactory,
            Some(id) if id != site => WrongSite,
            Some(_) => ReadContainer,
        },
        I::Container { configured: false } => DeliverOriginal,
        I::Container { configured: true } => ScanReservations,
        I::Bonus { amount } if amount <= 0 => Next,
        I::Bonus { .. } => ReadBalance,
        I::Room {
            occupied,
            distinct,
            slots,
        } if full(occupied, distinct, slots) => HoldAll,
        I::Room { .. } => ReadCapacity,
        I::Split {
            amount,
            balance,
            reserved,
            extra,
            occupied,
            distinct,
            slots,
            capacity,
        } => {
            if amount <= 0 {
                return Next;
            }
            let units = amount as u64;
            let used = (balance.max(0) as u64)
                .saturating_add(reserved)
                .saturating_add(extra);
            let delivered = if full(occupied, distinct, slots) {
                0
            } else {
                capacity.map_or(units, |cap| cap.saturating_sub(used).min(units))
            };
            Partition {
                delivered,
                held: units - delivered,
                extra: extra.saturating_add(delivered),
                occupy: delivered > 0 && !occupied,
            }
        }
        I::Mask { enabled: false, .. } | I::Mask { revealed: None, .. } => LegacyNone,
        I::Mask {
            revealed: Some(false),
            ..
        } => Hidden,
        I::Mask { .. } => ReadSummary,
        I::Summary { trigger, tick } => Show {
            trigger: trigger.unwrap_or(Trigger::CumulativeMiningThreshold),
            tick: tick.unwrap_or(0),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision, Decision::*, Fragment, Input, Trigger, decide};
    use serde_json::json;

    #[test]
    fn private_terms_use_distinct_seed_bytes() {
        let seed = |prefix| {
            decide(Input::Seed {
                prefix,
                fragment: Fragment::Ice,
            })
        };
        assert_eq!(
            seed([5, 6, 8, 2]),
            Seeded {
                tier: "decoy_empty",
                threshold: 3,
                material: None,
                amount: 0,
            }
        );
        for tag in [1, 2, 3] {
            assert_eq!(
                seed([tag, 4, 8, 1]),
                Seeded {
                    tier: "rich_ore_pocket",
                    threshold: 6,
                    material: Some("water_ice_fuel"),
                    amount: 12,
                }
            );
        }
        assert_eq!(
            seed([9, 5, 8, 2]),
            Seeded {
                tier: "ancient_salvage_cache",
                threshold: 2,
                material: Some("hardware_part"),
                amount: 3,
            }
        );
    }

    #[test]
    fn mining_detection_preserves_raw_tokens_and_positive_quantities() {
        let recipe = |id: &str| decide(Input::Recipe { id: id.into() });
        assert_eq!(recipe("recipe.miner.extract_iron_ore"), ReadSite);
        assert_eq!(recipe("miner.EXTRACT_"), ReadProducts);
        let product = |material: &str, amount| {
            decide(Input::Product {
                material: material.into(),
                amount,
            })
        };
        assert_eq!(product("resin_precursor", 1), ReadSite);
        assert_eq!(product("water_ice_fuel", 0), Next);
        assert_eq!(product("iron_ore ", 2), Next);
    }

    #[test]
    fn journaled_shortcuts_do_not_change_direct_cycle_updates() {
        let start = |journaled| {
            decide(Input::Start {
                journaled,
                delta: 0,
            })
        };
        assert_eq!(start(true), Next);
        assert_eq!(start(false), ReadRegistry);
        let registry = |journaled| {
            decide(Input::Registry {
                journaled,
                disabled: true,
            })
        };
        assert_eq!(registry(true), Next);
        assert_eq!(registry(false), ReadSlot);
        assert_eq!(
            decide(Input::Completion {
                accepted_batches: 0,
            }),
            Increment { delta: 1 }
        );
        let cycle = |prior| decide(Input::Cycle { prior, delta: 5 });
        assert_eq!(cycle(None), Next);
        assert_eq!(cycle(Some(u32::MAX - 1)), StoreCycles { settled: u32::MAX });
    }

    #[test]
    fn missing_and_repeated_reveals_stop_before_sensor_reads() {
        let slot = |revealed| {
            decide(Input::Slot {
                revealed,
                trigger: Trigger::SensorPackSurvey,
            })
        };
        assert_eq!(slot(None), NotConfigured);
        assert_eq!(slot(Some(true)), AlreadyRevealed);
        assert_eq!(slot(Some(false)), ReadFreshness);
        assert_eq!(decide(Input::Survey { eligible: false }), SensorRequired);
        assert_eq!(decide(Input::Survey { eligible: true }), ReadFactory);
    }

    #[test]
    fn threshold_equality_precedes_factory_and_container_access() {
        let mine = |settled| {
            decide(Input::Mining {
                settled,
                threshold: 3,
            })
        };
        assert_eq!(mine(2), ThresholdNotMet);
        assert_eq!(mine(3), ReadFactory);
        let factory = |factory_site| {
            decide(Input::Factory {
                site: 4,
                factory_site,
            })
        };
        assert_eq!(factory(None), MissingFactory);
        assert_eq!(factory(Some(3)), WrongSite);
        assert_eq!(factory(Some(4)), ReadContainer);
        assert_eq!(decide(Input::Container { configured: false }), DeliverOriginal);
        assert_eq!(decide(Input::Bonus { amount: 0 }), Next);
        assert_eq!(decide(Input::Bonus { amount: 1 }), ReadBalance);
    }

    #[test]
    fn full_slots_skip_the_capacity_key_only_for_new_kinds() {
        let room = |occupied, distinct, slots| {
            decide(Input::Room {
                occupied,
                distinct,
                slots,
            })
        };
        assert_eq!(room(false, 0, 0), HoldAll);
        assert_eq!(room(false, 1, 1), HoldAll);
        assert_eq!(room(false, u64::MAX, 1), HoldAll);
        assert_eq!(room(false, 0, 1), ReadCapacity);
        assert_eq!(room(true, 1, 1), ReadCapacity);
    }

    fn split(occupied: bool, distinct: u64, extra: u64, capacity: Option<u64>) -> Decision {
        decide(Input::Split {
            amount: 6,
            balance: 3,
            reserved: 0,
            extra,
            occupied,
            distinct,
            slots: 1,
            capacity,
        })
    }

    #[test]
    fn partial_delivery_and_duplicates_conserve_every_stack() {
        for (occupied, distinct, extra, capacity, fit) in [
            (true, 1, 0, Some(5), 2),
            (true, 1, 2, Some(5), 0),
            (false, 1, 0, None, 0),
            (false, 0, 0, Some(0), 0),
            (false, 0, 0, None, 6),
        ] {
            assert_eq!(
                split(occupied, distinct, extra, capacity),
                Partition {
                    delivered: fit,
                    held: 6 - fit,
                    extra: extra + fit,
                    occupy: !occupied && fit > 0,
                }
            );
        }
    }

    #[test]
    fn reservations_saturate_without_creating_room() {
        let result = decide(Input::Split {
            amount: 6,
            balance: i64::MIN,
            reserved: u64::MAX,
            extra: 2,
            occupied: true,
            distinct: 1,
            slots: 1,
            capacity: Some(u64::MAX),
        });
        assert_eq!(
            result,
            Partition {
                delivered: 0,
                held: 6,
                extra: 2,
                occupy: false,
            }
        );
    }

    #[test]
    fn public_mask_omits_private_terms_until_revealed() {
        let mask = |enabled, revealed| decide(Input::Mask { enabled, revealed });
        assert_eq!(mask(false, Some(true)), LegacyNone);
        assert_eq!(mask(true, None), LegacyNone);
        let hidden = serde_json::to_value(mask(true, Some(false))).unwrap();
        assert_eq!(hidden, json!({"kind":"hidden"}));
        assert_eq!(mask(true, Some(true)), ReadSummary);
        let summary = decide(Input::Summary {
            trigger: None,
            tick: None,
        });
        assert_eq!(
            summary,
            Show {
                trigger: Trigger::CumulativeMiningThreshold,
                tick: 0,
            }
        );
    }

    #[test]
    fn strict_wire_distinguishes_unbounded_from_missing() {
        let mut action = json!({
            "kind":"split","amount":6,"balance":3,"reserved":0,"extra":0,
            "occupied":true,"distinct":1,"slots":1
        });
        assert!(serde_json::from_value::<Input>(action.clone()).is_err());
        action["capacity"] = json!(null);
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let result = decide(serde_cbor::from_slice(&bytes).unwrap());
        assert_eq!(result, split(true, 1, 0, None));
        action["reward_tier"] = json!(1);
        assert!(serde_json::from_value::<Input>(action).is_err());
    }
}
