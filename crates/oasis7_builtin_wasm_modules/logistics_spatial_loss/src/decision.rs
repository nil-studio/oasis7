//! The host binds the clock, path, paid endpoints and registry snapshot.
//! Use the effective modifier from gameplay.spatial_crisis. Probe each
//! anchor in original order, ending the row on the first match. Only
//! Finish caps the result. A failed paid read aborts the entire operation.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Fold {
    multiplier: u32,
    surcharge: u64,
}

const START: Fold = Fold {
    multiplier: 10_000,
    surcharge: 0,
};

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Modifier {
    route_loss_multiplier_bps: u32,
    route_loss_surcharge_bps_per_km: u32,
    power_attenuation_bps: u32,
    ambient_wear_multiplier_bps: u32,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Probe {
    Begin {},
    Edge { edge_id: String, route_id: String },
    Chunk { anchor: [i32; 3], endpoint: [i32; 3] },
    End {},
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Start {
        base_bps: i64,
        distance_km: i64,
    },
    Registry {
        base_bps: i64,
        available: bool,
        paged: bool,
        empty: bool,
    },
    Row {
        fold: Fold,
        effective: Modifier,
        probe: Probe,
    },
    Finish {
        fold: Fold,
        base_bps: i64,
        distance_km: i64,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    ReadRegistry,
    NextRow { fold: Fold },
    NextProbe,
    Loss { bps: i64 },
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I, Probe as P};

    match input {
        I::Start {
            base_bps,
            distance_km,
        } if distance_km <= 0 => Loss {
            bps: base_bps.max(0),
        },
        I::Start { .. } => ReadRegistry,
        I::Registry {
            base_bps,
            available,
            paged,
            empty,
        } if !available || (paged && empty) => Loss {
            bps: base_bps.max(0),
        },
        I::Registry { .. } => NextRow { fold: START },
        I::Row {
            mut fold,
            effective: m,
            probe,
        } => {
            let identity = m.route_loss_multiplier_bps == 10_000
                && m.route_loss_surcharge_bps_per_km == 0
                && m.power_attenuation_bps == 0
                && m.ambient_wear_multiplier_bps == 10_000;
            if identity {
                return NextRow { fold };
            }
            let hit = match probe {
                P::Begin {} => return NextProbe,
                P::End {} => return NextRow { fold },
                P::Edge { edge_id, route_id } => edge_id == route_id,
                P::Chunk { anchor, endpoint } => anchor == endpoint,
            };
            if !hit {
                return NextProbe;
            }
            fold.multiplier = fold.multiplier.max(m.route_loss_multiplier_bps);
            fold.surcharge = fold
                .surcharge
                .saturating_add(u64::from(m.route_loss_surcharge_bps_per_km));
            NextRow { fold }
        }
        I::Finish {
            fold,
            base_bps,
            distance_km,
        } => {
            let scaled = i128::from(base_bps.max(0))
                .saturating_mul(i128::from(fold.multiplier))
                .saturating_add(9_999)
                / 10_000;
            let extra = i128::from(distance_km).saturating_mul(i128::from(fold.surcharge));
            Loss {
                bps: scaled.saturating_add(extra).clamp(0, 10_000) as i64,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision, Decision::*, Fold, Input, Modifier, Probe, START, decide};

    const STORM: Modifier = Modifier {
        route_loss_multiplier_bps: 12_000,
        route_loss_surcharge_bps_per_km: 25,
        power_attenuation_bps: 1500,
        ambient_wear_multiplier_bps: 12_500,
    };

    fn row(fold: Fold, effective: Modifier, probe: Probe) -> Decision {
        decide(Input::Row {
            fold,
            effective,
            probe,
        })
    }

    fn finish(fold: Fold, base_bps: i64, distance_km: i64) -> Decision {
        decide(Input::Finish {
            fold,
            base_bps,
            distance_km,
        })
    }

    #[test]
    fn nonpositive_distance_does_not_read_registry_or_cap_base() {
        let start = |distance_km| {
            decide(Input::Start {
                base_bps: 12_000,
                distance_km,
            })
        };
        assert_eq!(start(-1), Loss { bps: 12_000 });
        assert_eq!(start(0), Loss { bps: 12_000 });
        assert_eq!(start(1), ReadRegistry);
    }

    #[test]
    fn only_paged_returns_early_for_an_empty_decoded_registry() {
        let registry = |available, paged| {
            decide(Input::Registry {
                base_bps: 12_000,
                available,
                paged,
                empty: true,
            })
        };
        assert_eq!(registry(false, false), Loss { bps: 12_000 });
        assert_eq!(registry(true, true), Loss { bps: 12_000 });
        assert_eq!(registry(true, false), NextRow { fold: START });
        assert_eq!(finish(START, 12_000, 1), Loss { bps: 10_000 });
    }

    #[test]
    fn only_the_complete_identity_skips_anchor_reads() {
        let neutral = Modifier {
            route_loss_multiplier_bps: 10_000,
            route_loss_surcharge_bps_per_km: 0,
            power_attenuation_bps: 0,
            ambient_wear_multiplier_bps: 10_000,
        };
        let begin = |m| row(START, m, Probe::Begin {});
        assert_eq!(begin(neutral), NextRow { fold: START });
        let power = Modifier {
            power_attenuation_bps: 1,
            ..neutral
        };
        assert_eq!(begin(power), NextProbe);
        assert_eq!(row(START, power, Probe::End {}), NextRow { fold: START });
    }

    #[test]
    fn edge_stops_at_first_exact_match_even_on_repeated_routes() {
        let edge = |id: &str| {
            row(
                START,
                STORM,
                Probe::Edge {
                    edge_id: "r".into(),
                    route_id: id.into(),
                },
            )
        };
        assert_eq!(edge("r "), NextProbe);
        let fold = Fold {
            multiplier: 12_000,
            surcharge: 25,
        };
        assert_eq!(edge("r"), NextRow { fold });
    }

    #[test]
    fn chunk_hit_takes_maximum_multiplier_and_adds_surcharge_once() {
        let prior = Fold {
            multiplier: 16_000,
            surcharge: 75,
        };
        let test = |endpoint| {
            row(
                prior,
                STORM,
                Probe::Chunk {
                    anchor: [-1, 2, 3],
                    endpoint,
                },
            )
        };
        assert_eq!(test([-1, 2, 4]), NextProbe);
        let fold = Fold {
            multiplier: 16_000,
            surcharge: 100,
        };
        assert_eq!(test([-1, 2, 3]), NextRow { fold });
        assert_eq!(finish(fold, 101, 3), Loss { bps: 462 });
        assert_eq!(finish(fold, -1, 1), Loss { bps: 100 });
    }

    #[test]
    fn surcharge_saturates_and_wide_final_arithmetic_caps() {
        let prior = Fold {
            multiplier: 12_000,
            surcharge: u64::MAX - 1,
        };
        let hit = Probe::Chunk {
            anchor: [0; 3],
            endpoint: [0; 3],
        };
        let fold = Fold {
            multiplier: 12_000,
            surcharge: u64::MAX,
        };
        assert_eq!(row(prior, STORM, hit), NextRow { fold });
        let extreme = finish(fold, i64::MAX, i64::MAX);
        assert_eq!(extreme, Loss { bps: 10_000 });
    }
}
