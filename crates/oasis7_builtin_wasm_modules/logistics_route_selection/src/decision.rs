//! One already metered step of path_cost or wins. The host binds the
//! nonempty path, amount, subtotals and cursor, and owns graph traversal,
//! capacity, explicit-route precedence and the final distance limit.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathCost {
    distance_km: i64,
    tariff: i64,
    loss: i64,
    hops: u8,
}

impl PathCost {
    fn rank(self) -> (u64, i64, i64, u8) {
        // Zero km ranks at zero ticks even for a routed shipment.
        let ticks = match self.distance_km {
            0 => 0,
            km => (km.max(1) as u64).div_ceil(100),
        };
        (ticks, self.tariff, self.loss, self.hops)
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Segment {
        distance_km: i64,
        tariff: i64,
        segment_km: i64,
        tariff_per_unit: i64,
        amount: i64,
        last: bool,
    },
    // The first edge's exact material key selects the base profile.
    // Spatial adjustments apply to dispatch, not to candidate ranking.
    Profile {
        distance_km: i64,
        tariff: i64,
        amount: i64,
        loss_bps: i64,
    },
    Compare {
        candidate: PathCost,
        prior: PathCost,
    },
    // Only the current pair of outer map keys, in path order.
    CompareId {
        candidate: String,
        prior: String,
        last: bool,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Unpriceable,
    NextSegment {
        distance_km: i64,
        tariff: i64,
    },
    ReadProfile {
        distance_km: i64,
        tariff: i64,
    },
    Priced {
        distance_km: i64,
        tariff: i64,
        loss: i64,
    },
    Replace,
    Keep,
    ReadId,
}

fn compare<T: Ord>(candidate: T, prior: T, last: bool) -> Decision {
    let order = candidate.cmp(&prior);
    if order.is_lt() {
        Decision::Replace
    } else if order.is_eq() && !last {
        Decision::ReadId
    } else {
        Decision::Keep
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Segment {
            distance_km,
            tariff,
            segment_km,
            tariff_per_unit,
            amount,
            last,
        } => {
            let Some(distance_km) = distance_km.checked_add(segment_km) else {
                return Unpriceable;
            };
            let Some(tariff) = tariff_per_unit
                .checked_mul(amount)
                .and_then(|segment| tariff.checked_add(segment))
            else {
                return Unpriceable;
            };
            if last {
                ReadProfile { distance_km, tariff }
            } else {
                NextSegment { distance_km, tariff }
            }
        }
        Input::Profile {
            distance_km,
            tariff,
            amount,
            loss_bps,
        } => {
            if amount < 0 {
                return Unpriceable;
            }
            // Same saturation and single rounding as transit_loss_v1,
            // applied once to the entire path, never per segment.
            let loss = ((i128::from(amount)
                .saturating_mul(i128::from(distance_km))
                .saturating_mul(i128::from(loss_bps)))
                / 10_000)
                .clamp(0, i128::from(amount)) as i64;
            Priced {
                distance_km,
                tariff,
                loss,
            }
        }
        Input::Compare { candidate, prior } => compare(candidate.rank(), prior.rank(), false),
        Input::CompareId {
            candidate,
            prior,
            last,
        } => compare(candidate, prior, last),
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input::*, PathCost, decide};

    #[test]
    fn only_a_completed_path_reads_the_profile_and_rounds_once() {
        let step = |distance_km, tariff, tariff_per_unit, last| {
            decide(Segment {
                distance_km,
                tariff,
                segment_km: 50,
                tariff_per_unit,
                amount: 100,
                last,
            })
        };
        let NextSegment { distance_km, tariff } = step(0, 0, 2, false) else {
            panic!("expected a second segment");
        };
        assert_eq!((distance_km, tariff), (50, 200));
        let ReadProfile { distance_km, tariff } = step(distance_km, tariff, 1, true) else {
            panic!("expected a profile lookup");
        };
        assert_eq!(
            decide(Profile {
                distance_km,
                tariff,
                amount: 100,
                loss_bps: 5,
            }),
            Priced {
                distance_km: 100,
                tariff: 300,
                loss: 5,
            }
        );
    }

    #[test]
    fn overflow_stops_before_the_next_edge_or_profile() {
        let step = |distance_km, tariff, tariff_per_unit, last| {
            decide(Segment {
                distance_km,
                tariff,
                segment_km: 1,
                tariff_per_unit,
                amount: 2,
                last,
            })
        };
        assert_eq!(step(i64::MAX, 0, 1, false), Unpriceable);
        assert_eq!(step(0, 0, i64::MAX, true), Unpriceable);
        assert_eq!(step(0, i64::MAX - 1, 1, true), Unpriceable);
        assert_eq!(
            step(10_000, i64::MAX - 2, 1, true),
            ReadProfile {
                distance_km: 10_001,
                tariff: i64::MAX,
            }
        );
    }

    #[test]
    fn path_loss_saturates_and_stays_within_the_shipment() {
        let check = |distance_km, loss_bps, loss| {
            assert_eq!(
                decide(Profile {
                    distance_km,
                    tariff: 0,
                    amount: i64::MAX,
                    loss_bps,
                }),
                Priced {
                    distance_km,
                    tariff: 0,
                    loss,
                }
            );
        };
        check(0, 20, 0);
        check(500, 20, i64::MAX);
        check(i64::MAX, 10_000, i64::MAX);
    }

    #[test]
    fn rank_uses_ticks_then_tariff_then_loss_then_hops() {
        let prior = PathCost {
            distance_km: 100,
            tariff: 8,
            loss: 2,
            hops: 2,
        };
        let rank = |distance_km, tariff, loss, hops| {
            decide(Compare {
                candidate: PathCost {
                    distance_km,
                    tariff,
                    loss,
                    hops,
                },
                prior,
            })
        };
        assert_eq!(rank(0, 9, 0, 3), Replace);
        assert_eq!(rank(101, 0, 0, 1), Keep);
        assert_eq!(rank(100, 7, 3, 3), Replace);
        assert_eq!(rank(99, 8, 3, 1), Keep);
        assert_eq!(rank(99, 8, 2, 1), Replace);
        assert_eq!(rank(99, 8, 2, 2), ReadId);
    }

    #[test]
    fn first_distinct_outer_key_wins_and_exact_ties_keep_the_prior() {
        let key = |candidate: &str, prior: &str, last| {
            decide(CompareId {
                candidate: candidate.into(),
                prior: prior.into(),
                last,
            })
        };
        assert_eq!(key("a", "a", false), ReadId);
        assert_eq!(key("b", "a", false), Keep);
        assert_eq!(key("a ", "a", true), Keep);
        assert_eq!(key("a-10", "a-2", true), Replace);
        assert_eq!(key("b", "b", true), Keep);
    }
}
