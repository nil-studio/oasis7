//! Construction power and material obligation after site and anchor admission.
//! M4 recipe constants do not replace the current construction power profile.
//! Bind factory IDs by injective raw-key handles. Keep the admitted profile
//! revision, mode, builder, ledger, clock and exact cost list on one snapshot.
//!
//! The host pays all reads. Reserve the complete scratch obligation only
//! after a successful electricity check, including the original kind scans.
//! In preview mode with validation disabled leave both material maps empty.
//! Otherwise visit every cost in order. Feed nonempty UTF-8 chunks of a raw
//! kind until its first nonblank chunk or end. Only then look up its exact
//! untrimmed key. After all additions, read balances in global BTree order.
//! No state escapes on a denied item, read failure or interruption. Install
//! the before/after pairs and original profile evidence with the event only.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Power {
    factory: u64,
    active: bool,
    revision: u64,
    electricity: i64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Profile {
        factory: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        power: Option<Power>,
    },
    Electricity {
        requested: i64,
        available: i64,
        validate_materials: bool,
    },
    Cost {
        text: String,
        last: bool,
        amount: i64,
    },
    Aggregate {
        prior: i64,
        amount: i64,
    },
    Material {
        requested: i64,
        available: i64,
    },
    Finish {
        now: u64,
        build_time_ticks: u32,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidPrefix,
    UnknownProfile,
    StaleProfile,
    ReadElectricity { requested: i64 },
    InsufficientPower { requested: i64, available: i64 },
    Reserve { after: i64, scan_costs: bool },
    ReadMore,
    InvalidCost,
    ReadAggregate { amount: i64 },
    CostOverflow,
    SetAggregate { total: i64 },
    InsufficientMaterial { requested: i64, available: i64 },
    RecordBalance { before: i64, after: i64 },
    Ready { ready_at: u64 },
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;

    match input {
        Input::Profile { power: None, .. } => UnknownProfile,
        Input::Profile {
            factory,
            power: Some(power),
        } => {
            if power.factory != factory
                || !power.active
                || power.revision == 0
                || power.electricity < 0
            {
                StaleProfile
            } else {
                ReadElectricity {
                    requested: power.electricity,
                }
            }
        }
        Input::Electricity {
            requested,
            available,
            validate_materials,
        } => {
            if requested < 0 {
                InvalidPrefix
            } else if available < requested {
                InsufficientPower {
                    requested,
                    available,
                }
            } else {
                Reserve {
                    after: available - requested,
                    scan_costs: validate_materials,
                }
            }
        }
        Input::Cost { text, last, amount } => {
            if text.len() > 256 || (!last && text.is_empty()) {
                InvalidPrefix
            } else if amount <= 0 {
                InvalidCost
            } else if !text.trim().is_empty() {
                ReadAggregate { amount }
            } else if last {
                InvalidCost
            } else {
                ReadMore
            }
        }
        Input::Aggregate { prior, amount } => {
            if prior < 0 || amount <= 0 {
                InvalidPrefix
            } else if let Some(total) = prior.checked_add(amount) {
                SetAggregate { total }
            } else {
                CostOverflow
            }
        }
        Input::Material {
            requested,
            available,
        } => {
            if requested <= 0 {
                InvalidPrefix
            } else if available < requested {
                InsufficientMaterial {
                    requested,
                    available,
                }
            } else {
                RecordBalance {
                    before: available,
                    after: available - requested,
                }
            }
        }
        Input::Finish {
            now,
            build_time_ticks,
        } => Ready {
            ready_at: now.saturating_add(u64::from(build_time_ticks.max(1))),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::{Input, Power, decide};
    use serde_json::json;

    fn power() -> Power {
        Power {
            factory: 9,
            active: true,
            revision: 6,
            electricity: 0,
        }
    }

    fn check(power: Option<Power>) -> super::Decision {
        decide(Input::Profile { factory: 9, power })
    }

    #[test]
    fn require_live_power_even_for_free_construction() {
        assert_eq!(check(None), UnknownProfile);
        assert_eq!(check(Some(power())), ReadElectricity { requested: 0 });
        for row in [
            Power {
                active: false,
                ..power()
            },
            Power {
                factory: 10,
                ..power()
            },
            Power {
                revision: 0,
                ..power()
            },
            Power {
                electricity: -1,
                ..power()
            },
        ] {
            assert_eq!(check(Some(row)), StaleProfile);
        }
    }

    #[test]
    fn preview_skips_materials_but_never_power() {
        for validate_materials in [true, false] {
            let request = |available| Input::Electricity {
                requested: 4,
                available,
                validate_materials,
            };
            assert_eq!(
                decide(request(3)),
                InsufficientPower {
                    requested: 4,
                    available: 3,
                }
            );
            assert_eq!(
                decide(request(4)),
                Reserve {
                    after: 0,
                    scan_costs: validate_materials,
                }
            );
        }
    }

    #[test]
    fn abnormal_negative_balance_cannot_even_pay_zero() {
        assert_eq!(
            decide(Input::Electricity {
                requested: 0,
                available: i64::MIN,
                validate_materials: true,
            }),
            InsufficientPower {
                requested: 0,
                available: i64::MIN,
            }
        );
    }

    #[test]
    fn long_whitespace_and_raw_names() {
        let cost = |text: &str, last, amount| {
            decide(Input::Cost {
                text: text.into(),
                last,
                amount,
            })
        };
        assert_eq!(cost(&" ".repeat(256), false, 4), ReadMore);
        assert_eq!(cost("\u{3000}", true, 4), InvalidCost);
        assert_eq!(cost(" ore ", true, 4), ReadAggregate { amount: 4 });
        assert_eq!(cost("ore", true, 0), InvalidCost);
        assert_eq!(cost("", true, 4), InvalidCost);
        assert_eq!(cost("", false, 4), InvalidPrefix);
        assert_eq!(cost(&"a".repeat(257), true, 4), InvalidPrefix);
    }

    #[test]
    fn aggregate_duplicates_before_the_balance_read() {
        let add = |prior, amount| decide(Input::Aggregate { prior, amount });
        assert_eq!(add(2, 7), SetAggregate { total: 9 });
        assert_eq!(add(i64::MAX, 1), CostOverflow);
        assert_eq!(add(-1, 1), InvalidPrefix);
        let debit = |available| {
            decide(Input::Material {
                requested: 9,
                available,
            })
        };
        assert_eq!(
            debit(8),
            InsufficientMaterial {
                requested: 9,
                available: 8,
            }
        );
        assert_eq!(
            debit(9),
            RecordBalance {
                before: 9,
                after: 0,
            }
        );
    }

    #[test]
    fn minimum_duration_and_saturation() {
        let finish = |now, build_time_ticks| {
            decide(Input::Finish {
                now,
                build_time_ticks,
            })
        };
        assert_eq!(finish(8, 0), Ready { ready_at: 9 });
        assert_eq!(finish(8, 5), Ready { ready_at: 13 });
        assert_eq!(finish(u64::MAX, 2), Ready { ready_at: u64::MAX });
    }

    #[test]
    fn null_is_not_a_missing_profile_field() {
        let decode = serde_json::from_value::<Input>;
        assert!(decode(json!({"kind":"profile","factory":3})).is_err());
        let value = json!({"kind":"profile","factory":3,"power":null});
        let bytes = serde_cbor::to_vec(&value).unwrap();
        let input = serde_cbor::from_slice(&bytes).unwrap();
        assert_eq!(decide(input), UnknownProfile);
    }
}
