//! Read-only owner_energy_loop_projection. The host pins the viewer,
//! owner and time to one snapshot and binds all raw identities to exact
//! equality handles. Preserve the first-product, active-claim and balance
//! reads before this scan and the candidate list afterwards. Never debit
//! fuel or electricity here. A failed lookup is not an empty row.
//!
//! Scan factory values in map order. After ReadSpec use the original
//! factory_id and tags for Spec and power.generation_settlement Profile.
//! Use the latter's actual profile for Generator on the same factory.
//! Even a stalled thermal plant reads its input ledger. Only ReadOutput
//! enters power.site_attenuation on this site's time and registry. Feed
//! its final Output directly to Add. Start with zero counts and totals,
//! and carry each returned totals value without reordering or resampling.
//! Walk pending jobs in value order after the final factory. Net output
//! is a projection, not the owner's stock or a settlement authorization.
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

type Key = u64;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Totals {
    plants: u32,
    stalled: u32,
    miners: u32,
    gross: i64,
    demand: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Idle,
    Running,
    Blocked,
    Paused,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Plant {
    Radiation,
    Thermal,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Profile {
    NotPowerPlant,
    Profile {
        plant: Plant,
        #[serde(deserialize_with = "Option::deserialize")]
        fuel_kind: Option<String>,
    },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Attenuation {
    Output { amount: i64 },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Factory {
        totals: Totals,
        owner: Key,
        builder: Key,
        durability_ppm: i64,
        status: Status,
    },
    Spec {
        totals: Totals,
        operational: bool,
        factory_id: String,
        tags: Vec<String>,
    },
    Generator {
        totals: Totals,
        operational: bool,
        profile: Profile,
    },
    Fuel {
        totals: Totals,
        operational: bool,
        available: i64,
    },
    Add {
        totals: Totals,
        result: Attenuation,
    },
    Job {
        totals: Totals,
        owner: Key,
        requester: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        power_owner: Option<Key>,
        duration_ticks: u32,
        power_required: i64,
    },
    Finish {
        totals: Totals,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidProfile,
    ReadSpec { totals: Totals, operational: bool },
    ReadProfile { totals: Totals, operational: bool },
    ReadFuel { totals: Totals, operational: bool },
    ReadOutput { totals: Totals, gross: i64 },
    NextFactory { totals: Totals },
    NextJob { totals: Totals },
    Projection {
        totals: Totals,
        net_electricity_per_tick: i64,
        positive_net_self_sustaining: bool,
    },
}

fn miner(id: &str, tags: &[String]) -> bool {
    if id == "factory.miner.mk1" {
        return true;
    }
    let tags: BTreeSet<_> = tags
        .iter()
        .map(|t| t.trim().to_ascii_lowercase())
        .filter(|t| !t.is_empty())
        .collect();
    tags.len() == 2 && tags.contains("miner") && tags.contains("extraction")
}

fn generator(mut totals: Totals, active: bool, gross: i64) -> Decision {
    if active {
        totals.plants = totals.plants.saturating_add(1);
        Decision::ReadOutput { totals, gross }
    } else {
        totals.stalled = totals.stalled.saturating_add(1);
        Decision::NextFactory { totals }
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Factory {
            totals,
            owner,
            builder,
            durability_ppm,
            status,
        } => {
            if owner != builder {
                return NextFactory { totals };
            }
            let operational = durability_ppm > 0 && !matches!(status, Status::Paused);
            ReadSpec { totals, operational }
        }
        I::Spec {
            mut totals,
            operational,
            factory_id,
            tags,
        } => {
            if operational && miner(&factory_id, &tags) {
                totals.miners = totals.miners.saturating_add(1);
            }
            ReadProfile { totals, operational }
        }
        I::Generator {
            totals,
            operational,
            profile,
        } => match profile {
            Profile::NotPowerPlant => NextFactory { totals },
            Profile::Profile {
                plant: Plant::Radiation,
                fuel_kind: None,
            } => generator(totals, operational, 12),
            Profile::Profile {
                plant: Plant::Thermal,
                fuel_kind: Some(kind),
            } if kind == "carbon_fuel" => ReadFuel { totals, operational },
            _ => InvalidProfile,
        },
        I::Fuel {
            totals,
            operational,
            available,
        } => generator(totals, operational && available >= 1, 24),
        I::Add {
            mut totals,
            result: Attenuation::Output { amount },
        } => {
            totals.gross = totals.gross.saturating_add(amount);
            NextFactory { totals }
        }
        I::Job {
            mut totals,
            owner,
            requester,
            power_owner,
            duration_ticks,
            power_required,
        } => {
            if power_owner.unwrap_or(requester) == owner {
                let duration = i64::from(duration_ticks.max(1));
                // Match the native saturating numerator, even for i64::MAX.
                let per_tick = power_required.max(0).saturating_add(duration - 1) / duration;
                totals.demand = totals.demand.saturating_add(per_tick);
            }
            NextJob { totals }
        }
        I::Finish { totals } => {
            let net = totals.gross.saturating_sub(totals.demand);
            Projection {
                totals,
                net_electricity_per_tick: net,
                positive_net_self_sustaining: totals.plants > 0 && totals.miners > 0 && net > 0,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Attenuation, Decision::*, Input::*, Plant, Profile, Status, Totals, decide, miner};

    const ZERO: Totals = Totals {
        plants: 0,
        stalled: 0,
        miners: 0,
        gross: 0,
        demand: 0,
    };

    #[test]
    fn owner_and_pause_control_probe_order() {
        let visit = |builder, durability_ppm, status| {
            decide(Factory {
                totals: ZERO,
                owner: 1,
                builder,
                durability_ppm,
                status,
            })
        };
        assert_eq!(visit(2, 9, Status::Running), NextFactory { totals: ZERO });
        for (ppm, status, operational) in [
            (0, Status::Idle, false),
            (1, Status::Blocked, true),
            (1, Status::Paused, false),
        ] {
            assert_eq!(
                visit(1, ppm, status),
                ReadSpec {
                    totals: ZERO,
                    operational
                }
            );
        }
    }

    #[test]
    fn miner_tags_are_an_exact_normalized_set() {
        assert!(miner("factory.miner.mk1", &[]));
        assert!(!miner(" factory.miner.mk1", &[]));
        let mut tags = vec!["".into(), "Miner ".into(), "miner".into(), " extraction".into()];
        assert!(miner("other", &tags));
        tags.push("extra".into());
        assert!(!miner("other", &tags));
    }

    #[test]
    fn paused_thermal_reads_fuel_and_counts_one_stall() {
        let read = decide(Generator {
            totals: ZERO,
            operational: false,
            profile: Profile::Profile {
                plant: Plant::Thermal,
                fuel_kind: Some("carbon_fuel".into()),
            },
        });
        assert_eq!(
            read,
            ReadFuel {
                totals: ZERO,
                operational: false
            }
        );
        for (operational, available) in [(false, 1), (true, 0)] {
            let result = decide(Fuel {
                totals: ZERO,
                operational,
                available,
            });
            assert_eq!(
                result,
                NextFactory {
                    totals: Totals { stalled: 1, ..ZERO }
                }
            );
        }
    }

    #[test]
    fn full_attenuation_keeps_active_count() {
        let output = decide(Generator {
            totals: ZERO,
            operational: true,
            profile: Profile::Profile {
                plant: Plant::Radiation,
                fuel_kind: None,
            },
        });
        let ReadOutput { totals, gross } = output else {
            panic!()
        };
        assert_eq!((totals.plants, gross), (1, 12));
        let result = Attenuation::Output { amount: 0 };
        assert_eq!(decide(Add { totals, result }), NextFactory { totals });
    }

    #[test]
    fn explicit_payer_precedes_requester() {
        for (requester, power_owner, demand) in [(1, Some(2), 0), (2, Some(1), 3), (1, None, 3)] {
            let result = decide(Job {
                totals: ZERO,
                owner: 1,
                requester,
                power_owner,
                duration_ticks: 3,
                power_required: 7,
            });
            assert_eq!(
                result,
                NextJob {
                    totals: Totals { demand, ..ZERO }
                }
            );
        }
    }

    #[test]
    fn zero_duration_and_signed_saturating_numerator() {
        let samples = [(5, 0, 5), (-1, 0, 0), (i64::MAX, 2, i64::MAX / 2)];
        for (power_required, duration_ticks, demand) in samples {
            let result = decide(Job {
                totals: ZERO,
                owner: 1,
                requester: 1,
                power_owner: None,
                duration_ticks,
                power_required,
            });
            assert_eq!(
                result,
                NextJob {
                    totals: Totals { demand, ..ZERO }
                }
            );
        }
    }

    #[test]
    fn counts_and_totals_saturate() {
        let totals = Totals {
            plants: u32::MAX,
            gross: i64::MAX,
            ..ZERO
        };
        assert_eq!(
            decide(Fuel {
                totals,
                operational: true,
                available: 1
            }),
            ReadOutput { totals, gross: 24 }
        );
        let result = Attenuation::Output { amount: 1 };
        assert_eq!(decide(Add { totals, result }), NextFactory { totals });
    }

    #[test]
    fn self_sustaining_requires_all_three_conditions() {
        let samples = [(0, 1, 0, false), (1, 0, 0, false), (1, 1, 5, false), (1, 1, 4, true)];
        for (plants, miners, demand, yes) in samples {
            let totals = Totals {
                plants,
                miners,
                demand,
                gross: 5,
                ..ZERO
            };
            assert_eq!(
                decide(Finish { totals }),
                Projection {
                    totals,
                    net_electricity_per_tick: 5 - demand,
                    positive_net_self_sustaining: yes
                }
            );
        }
    }
}
