//! System order pool caps for signed NodePointsSettlementApplied and replay.
//! This is separate from the main-token bridge and from unsigned mint preparation.
//!
//! After the original report identity and uniqueness checks, bind all calls
//! to the same epoch, budget and immutable list. Node is the dense lexical
//! ordinal of the exact node ID across that list. Never drop zero-point rows.
//! Feed Sum and Bases in report order. Keep all pages private. If Rank is
//! requested, merge the returned runs by ascending key and feed Award in
//! that order. Only Ready allows using the assembled caps for record checks.
//!
//! Check a record after binding its source points, before duplicate and
//! signature checks. Only after those checks pass, Charge against the latest
//! private budget. The host keeps all reads, metering, proofs, diagnostics,
//! conservation checks and atomic publication. InvalidInput aborts the frame.
use serde::{Deserialize, Serialize};

const PAGE: usize = 16;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    node: u64,
    points: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Share {
    key: [u64; 2],
    cap: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Budget {
    #[serde(deserialize_with = "Option::deserialize")]
    cap: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    allocated: Option<u64>,
    remaining: u64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Begin {
        #[serde(deserialize_with = "Option::deserialize")]
        total_budget: Option<u64>,
        has_caps: bool,
        count: u64,
    },
    Sum {
        count: u64,
        start: u64,
        subtotal: u64,
        points: Vec<u64>,
    },
    Bases {
        count: u64,
        start: u64,
        total_budget: u64,
        total_points: u64,
        distributed: u64,
        rows: Vec<Row>,
    },
    Award {
        count: u64,
        start: u64,
        rounds: u64,
        prefix: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        previous: Option<[u64; 2]>,
        shares: Vec<Share>,
    },
    Check {
        points: u64,
        points_per_credit: u64,
        minted: u64,
    },
    Charge {
        minted: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        budget: Option<Budget>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Next {
    Bases { start: u64, distributed: u64 },
    Rank { rounds: u64, prefix: u64 },
    Award { start: u64, previous: [u64; 2] },
    Ready,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidInput,
    KeepCaps,
    SumPage { start: u64, subtotal: u64 },
    PointsOverflow,
    ReadBases { total_points: u64 },
    Page { shares: Vec<Share>, next: Next },
    ZeroMint,
    AbovePoints { cap: u64 },
    CheckEvidence,
    Unbudgeted,
    AboveNode { remaining: u64 },
    AbovePool { remaining: u64 },
    Debit { allocated: u64, remaining: u64 },
}

fn fits(count: u64, start: u64, size: usize) -> bool {
    (1..=PAGE).contains(&size) && start < count && size as u64 <= count - start
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Begin {
            total_budget,
            has_caps,
            count,
        } => {
            if has_caps || total_budget.unwrap_or(0) == 0 || count == 0 {
                KeepCaps
            } else {
                SumPage {
                    start: 0,
                    subtotal: 0,
                }
            }
        }
        Input::Sum {
            count,
            start,
            subtotal,
            points,
        } => {
            if !fits(count, start, points.len()) || (start == 0 && subtotal != 0) {
                return InvalidInput;
            }
            let end = start + points.len() as u64;
            let Some(total_points) = points.into_iter().try_fold(subtotal, u64::checked_add) else {
                return PointsOverflow;
            };
            if end < count {
                SumPage {
                    start: end,
                    subtotal: total_points,
                }
            } else if total_points == 0 {
                KeepCaps
            } else {
                ReadBases { total_points }
            }
        }
        Input::Bases {
            count,
            start,
            total_budget,
            total_points,
            mut distributed,
            rows,
        } => {
            if !fits(count, start, rows.len())
                || total_budget == 0
                || total_points == 0
                || (start == 0 && distributed != 0)
            {
                return InvalidInput;
            }
            let end = start + rows.len() as u64;
            let mut shares = Vec::with_capacity(rows.len());
            for row in rows {
                if row.node >= count || row.points > total_points {
                    return InvalidInput;
                }
                // Native multiplication saturates at u64::MAX before division.
                let cap = total_budget.saturating_mul(row.points) / total_points;
                distributed = distributed.saturating_add(cap);
                shares.push(Share {
                    key: [u64::MAX - row.points, row.node],
                    cap,
                });
            }
            if distributed > total_budget {
                return InvalidInput;
            }
            shares.sort_unstable_by_key(|share| share.key);
            let next = if end < count {
                Next::Bases {
                    start: end,
                    distributed,
                }
            } else if distributed == total_budget {
                Next::Ready
            } else {
                let remainder = total_budget - distributed;
                Next::Rank {
                    rounds: remainder / count,
                    prefix: remainder % count,
                }
            };
            Page { shares, next }
        }
        Input::Award {
            count,
            start,
            rounds,
            prefix,
            mut previous,
            mut shares,
        } => {
            if !fits(count, start, shares.len())
                || prefix >= count
                || (rounds == 0 && prefix == 0)
                || (start == 0) != previous.is_none()
            {
                return InvalidInput;
            }
            for (offset, share) in shares.iter_mut().enumerate() {
                if share.key[1] >= count || previous.is_some_and(|key| key >= share.key) {
                    return InvalidInput;
                }
                previous = Some(share.key);
                let extra = u64::from(start + (offset as u64) < prefix);
                share.cap = share.cap.saturating_add(rounds).saturating_add(extra);
            }
            let end = start + shares.len() as u64;
            let next = if end == count {
                Next::Ready
            } else {
                Next::Award {
                    start: end,
                    previous: shares[shares.len() - 1].key,
                }
            };
            Page { shares, next }
        }
        Input::Check {
            points,
            points_per_credit,
            minted,
        } => {
            let Some(cap) = points.checked_div(points_per_credit) else {
                return InvalidInput;
            };
            if minted == 0 {
                ZeroMint
            } else if minted > cap {
                AbovePoints { cap }
            } else {
                CheckEvidence
            }
        }
        Input::Charge { minted, budget } => {
            if minted == 0 {
                return InvalidInput;
            }
            let Some(budget) = budget else {
                return Unbudgeted;
            };
            let allocated = budget.allocated.unwrap_or(0);
            let remaining = budget.cap.unwrap_or(0).saturating_sub(allocated);
            if minted > remaining {
                AboveNode { remaining }
            } else if minted > budget.remaining {
                AbovePool {
                    remaining: budget.remaining,
                }
            } else {
                Debit {
                    allocated: allocated.saturating_add(minted),
                    remaining: budget.remaining - minted,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::*;
    use serde_json::json;

    fn base(total_budget: u64, total_points: u64, points: &[u64]) -> Decision {
        decide(Input::Bases {
            count: points.len() as u64,
            start: 0,
            total_budget,
            total_points,
            distributed: 0,
            rows: points
                .iter()
                .enumerate()
                .map(|(i, &points)| Row {
                    node: i as u64,
                    points,
                })
                .collect(),
        })
    }

    fn credit(cap: Option<u64>, allocated: Option<u64>, remaining: u64) -> Decision {
        decide(Input::Charge {
            minted: 3,
            budget: Some(Budget {
                cap,
                allocated,
                remaining,
            }),
        })
    }

    #[test]
    fn initialized_or_absent_pools_skip_the_entire_points_pass() {
        let begin = |total_budget, has_caps, count| {
            decide(Input::Begin {
                total_budget,
                has_caps,
                count,
            })
        };
        assert_eq!(begin(None, false, 3), KeepCaps);
        assert_eq!(begin(Some(5), true, 3), KeepCaps);
        assert_eq!(begin(Some(0), false, 3), KeepCaps);
        assert_eq!(begin(Some(5), false, 0), KeepCaps);
        assert_eq!(
            begin(Some(5), false, 3),
            SumPage {
                start: 0,
                subtotal: 0
            }
        );
    }

    #[test]
    fn totals_are_global_and_overflow_is_a_domain_error() {
        let sum = |start, subtotal, points| {
            decide(Input::Sum {
                count: 3,
                start,
                subtotal,
                points,
            })
        };
        assert_eq!(sum(0, 0, vec![0, 0, 0]), KeepCaps);
        assert_eq!(
            sum(0, 0, vec![0, 8]),
            SumPage {
                start: 2,
                subtotal: 8
            }
        );
        assert_eq!(sum(2, 8, vec![2]), ReadBases { total_points: 10 });
        assert_eq!(sum(2, 8, vec![u64::MAX]), PointsOverflow);
    }

    #[test]
    fn exact_division_retains_zero_point_rows() {
        let Page { shares, next } = base(12, 6, &[2, 0, 4]) else {
            panic!("expected caps");
        };
        assert_eq!(next, Next::Ready);
        let caps: Vec<_> = shares.iter().map(|s| (s.key[1], s.cap)).collect();
        assert_eq!(caps, [(2, 8), (0, 4), (1, 0)]);
    }

    #[test]
    fn saturated_product_can_leave_multiple_complete_rounds() {
        let Page {
            shares,
            next: Next::Rank { rounds, prefix },
        } = base(u64::MAX, 4, &[2, 2])
        else {
            panic!("expected ranking");
        };
        assert_eq!(rounds, 1 << 62);
        assert_eq!(prefix, 1);
        let Page { shares, next } = decide(Input::Award {
            count: 2,
            start: 0,
            rounds,
            prefix,
            previous: None,
            shares,
        }) else {
            panic!("expected finished caps");
        };
        assert_eq!(next, Next::Ready);
        assert_eq!(shares[0].cap, 1 << 63);
        assert_eq!(shares[1].cap, (1 << 63) - 1);
    }

    #[test]
    fn pages_use_global_rank_and_break_ties_by_raw_id() {
        let run = |start, distributed, node, points| {
            decide(Input::Bases {
                count: 3,
                start,
                total_budget: 7,
                total_points: 5,
                distributed,
                rows: vec![Row { node, points }],
            })
        };
        let mut all = Vec::new();
        for (i, distributed, node, points) in [(0, 0, 2, 2), (1, 2, 0, 1), (2, 3, 1, 2)] {
            let Page { shares, next } = run(i, distributed, node, points) else {
                panic!("expected page");
            };
            if i == 2 {
                assert_eq!(next, Next::Rank { rounds: 0, prefix: 2 });
            }
            all.extend(shares);
        }
        all.sort_unstable_by_key(|s| s.key);
        let mut previous = None;
        let mut result = Vec::new();
        for (i, share) in all.into_iter().enumerate() {
            let Page { shares, next } = decide(Input::Award {
                count: 3,
                start: i as u64,
                rounds: 0,
                prefix: 2,
                previous,
                shares: vec![share],
            }) else {
                panic!("expected ranked page");
            };
            result.push((shares[0].key[1], shares[0].cap));
            previous = Some(share.key);
            if i == 2 {
                assert_eq!(next, Next::Ready);
            }
        }
        assert_eq!(result, [(1, 3), (2, 3), (0, 1)]);
    }

    #[test]
    fn a_zero_point_row_can_receive_a_full_round_after_saturation() {
        let Page {
            shares,
            next: Next::Rank { rounds, prefix },
        } = base(u64::MAX, u64::MAX, &[u64::MAX, 0])
        else {
            panic!("expected ranking");
        };
        assert_eq!((rounds, prefix), (u64::MAX / 2, 0));
        let Page { shares, .. } = decide(Input::Award {
            count: 2,
            start: 0,
            rounds,
            prefix,
            previous: None,
            shares,
        }) else {
            panic!("expected final page");
        };
        assert_eq!(shares[1].cap, u64::MAX / 2);
        assert_eq!(shares[0].cap + shares[1].cap, u64::MAX);
    }

    #[test]
    fn repeated_rank_and_oversize_pages_abort() {
        let key = [u64::MAX - 4, 0];
        let replay = Input::Award {
            count: 2,
            start: 1,
            rounds: 0,
            prefix: 1,
            previous: Some(key),
            shares: vec![Share { key, cap: 1 }],
        };
        assert_eq!(decide(replay), InvalidInput);
        assert_eq!(base(17, 17, &[1; 17]), InvalidInput);
        assert!(!fits(u64::MAX, u64::MAX - 1, 2));
    }

    #[test]
    fn record_limits_precede_duplicate_and_signature_checks() {
        let check = |minted| {
            decide(Input::Check {
                points: 11,
                points_per_credit: 4,
                minted,
            })
        };
        assert_eq!(check(0), ZeroMint);
        assert_eq!(check(3), AbovePoints { cap: 2 });
        assert_eq!(check(2), CheckEvidence);
    }

    #[test]
    fn node_headroom_precedes_pool_headroom_without_clipping() {
        assert_eq!(credit(None, None, 0), AboveNode { remaining: 0 });
        assert_eq!(credit(Some(2), Some(7), 0), AboveNode { remaining: 0 });
        assert_eq!(credit(Some(5), Some(3), 1), AboveNode { remaining: 2 });
        assert_eq!(credit(Some(6), Some(3), 1), AbovePool { remaining: 1 });
        assert_eq!(
            credit(Some(6), Some(3), 3),
            Debit {
                allocated: 6,
                remaining: 0
            }
        );
        assert_eq!(
            decide(Input::Charge {
                minted: 3,
                budget: None
            }),
            Unbudgeted
        );
    }

    #[test]
    fn absent_budget_must_be_explicit_on_the_wire() {
        let mut action = json!({"kind":"charge","minted":3});
        assert!(serde_json::from_value::<Input>(action.clone()).is_err());
        action["budget"] = json!({"cap":7,"allocated":2,"remaining":8});
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let result = decide(serde_cbor::from_slice(&bytes).unwrap());
        let expected = json!({"kind":"debit","allocated":5,"remaining":5});
        assert_eq!(serde_json::to_value(result).unwrap(), expected);
    }
}
