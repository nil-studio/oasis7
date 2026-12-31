//! Completion only. The host binds each step to the same pending job and
//! paid row. Null means a successful lookup with no row. Errors abort.
//!
//! Hot releases capacity for all route_ids before pricing the original
//! routes. Paged prices each latest row, updates its accrual, then reads
//! and releases that reservation. NoFee still needs release in Paged.
//! MissingEdge skips Paged reservation lookup. Keep duplicates in order. The singular
//! route_id participates in the completion index only.
//!
//! Store full owner accruals in the receipt, even at zero escrow. Walk them
//! in BTreeMap key order, checking Payout before charging for the next share.
//! A missing actor consumes its share. The host applies each actual credit
//! before continuing and owns ledger errors, requester activity and replay.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Release {
        sent: i64,
        #[serde(deserialize_with = "Option::deserialize")]
        reserved: Option<i64>,
    },
    Edge {
        sent: i64,
        #[serde(deserialize_with = "Option::deserialize")]
        per_unit: Option<i64>,
    },
    Accrue {
        edge_fee: i64,
        #[serde(deserialize_with = "Option::deserialize")]
        previous: Option<i64>,
    },
    Receipt {
        escrow: i64,
    },
    Payout {
        remaining: i64,
    },
    Share {
        remaining: i64,
        accrued: i64,
    },
    Owner {
        credit: i64,
        remaining: i64,
        present: bool,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    MissingEdge,
    Released {
        reserved: i64,
    },
    NoFee,
    ReadAccrual {
        edge_fee: i64,
    },
    Accrued {
        amount: i64,
    },
    Receipt {
        tariff_electricity_total: i64,
        governance_tax_electricity: i64,
    },
    Stop,
    ReadShare,
    ReadOwner {
        credit: i64,
        remaining: i64,
    },
    Credit {
        amount: i64,
        remaining: i64,
    },
    SkipOwner {
        remaining: i64,
    },
    InvalidContinuation,
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Release { reserved: None, .. } | Input::Edge { per_unit: None, .. } => MissingEdge,
        Input::Release {
            sent,
            reserved: Some(before),
        } => Released {
            reserved: before.saturating_sub(sent),
        },
        Input::Edge {
            sent,
            per_unit: Some(rate),
        } => {
            let edge_fee = rate.saturating_mul(sent).max(0);
            if edge_fee == 0 {
                NoFee
            } else {
                ReadAccrual { edge_fee }
            }
        }
        Input::Accrue { edge_fee, previous } => {
            if edge_fee <= 0 || previous.is_some_and(|n| n <= 0) {
                return InvalidContinuation;
            }
            Accrued {
                amount: previous.unwrap_or(0).saturating_add(edge_fee),
            }
        }
        Input::Receipt { escrow } => Receipt {
            tariff_electricity_total: escrow.max(0),
            governance_tax_electricity: 0,
        },
        Input::Payout { remaining: 0 } => Stop,
        Input::Payout { remaining } if remaining > 0 => ReadShare,
        Input::Share { remaining, accrued } if remaining > 0 && accrued > 0 => {
            let credit = accrued.min(remaining);
            ReadOwner {
                credit,
                remaining: remaining - credit,
            }
        }
        Input::Owner {
            credit,
            remaining,
            present,
        } if credit > 0 && remaining >= 0 => {
            if present {
                Credit {
                    amount: credit,
                    remaining,
                }
            } else {
                SkipOwner { remaining }
            }
        }
        _ => InvalidContinuation,
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input as I, decide};

    #[test]
    fn missing_edge_skips_both_passes_but_free_edge_still_releases() {
        let edge = |per_unit| decide(I::Edge { sent: 5, per_unit });
        let release = |reserved| decide(I::Release { sent: 5, reserved });
        assert_eq!(edge(None), MissingEdge);
        assert_eq!(release(None), MissingEdge);
        assert_eq!(edge(Some(-1)), NoFee);
        assert_eq!(edge(Some(0)), NoFee);
        assert_eq!(release(Some(3)), Released { reserved: -2 });
        assert_eq!(release(Some(i64::MIN)), Released { reserved: i64::MIN });
    }

    #[test]
    fn repeated_edges_use_latest_reservation_and_full_accrual() {
        let release = |n| decide(I::Release { sent: 4, reserved: Some(n) });
        let edge = || decide(I::Edge { sent: 4, per_unit: Some(3) });
        let add = |previous| decide(I::Accrue { edge_fee: 12, previous });
        for paged in [false, true] {
            if !paged {
                assert_eq!(release(9), Released { reserved: 5 });
                assert_eq!(release(5), Released { reserved: 1 });
            }
            assert_eq!(edge(), ReadAccrual { edge_fee: 12 });
            assert_eq!(add(None), Accrued { amount: 12 });
            if paged {
                assert_eq!(release(9), Released { reserved: 5 });
            }
            assert_eq!(edge(), ReadAccrual { edge_fee: 12 });
            assert_eq!(add(Some(12)), Accrued { amount: 24 });
            if paged {
                assert_eq!(release(5), Released { reserved: 1 });
            }
        }
        assert_eq!(add(Some(i64::MAX - 1)), Accrued { amount: i64::MAX });
        assert_eq!(
            decide(I::Edge { sent: i64::MAX, per_unit: Some(2) }),
            ReadAccrual { edge_fee: i64::MAX }
        );
    }

    #[test]
    fn receipt_floors_total_without_changing_owner_accruals() {
        for escrow in [i64::MIN, 0, 6, i64::MAX] {
            assert_eq!(
                decide(I::Receipt { escrow }),
                Receipt {
                    tariff_electricity_total: escrow.max(0),
                    governance_tax_electricity: 0,
                }
            );
        }
        assert_eq!(decide(I::Payout { remaining: 0 }), Stop);
    }

    #[test]
    fn missing_first_owner_consumes_share_and_second_credit_is_capped() {
        let share = |remaining, accrued| decide(I::Share { remaining, accrued });
        let owner = |credit, remaining, present| decide(I::Owner { credit, remaining, present });
        assert_eq!(decide(I::Payout { remaining: 10 }), ReadShare);
        assert_eq!(share(10, 7), ReadOwner { credit: 7, remaining: 3 });
        assert_eq!(owner(7, 3, false), SkipOwner { remaining: 3 });
        assert_eq!(decide(I::Payout { remaining: 3 }), ReadShare);
        assert_eq!(share(3, 24), ReadOwner { credit: 3, remaining: 0 });
        assert_eq!(owner(3, 0, true), Credit { amount: 3, remaining: 0 });
        assert_eq!(decide(I::Payout { remaining: 0 }), Stop);
    }

    #[test]
    fn no_redistribution_after_an_absent_owner_exhausts_the_total() {
        let share = I::Share {
            remaining: 1,
            accrued: i64::MAX,
        };
        assert_eq!(decide(share), ReadOwner { credit: 1, remaining: 0 });
        let owner = I::Owner {
            credit: 1,
            remaining: 0,
            present: false,
        };
        assert_eq!(decide(owner), SkipOwner { remaining: 0 });
        assert_eq!(decide(I::Payout { remaining: 0 }), Stop);
    }

    #[test]
    fn invalid_continuations_never_request_actor_or_credit() {
        assert_eq!(decide(I::Payout { remaining: -1 }), InvalidContinuation);
        let share = |remaining, accrued| decide(I::Share { remaining, accrued });
        assert_eq!(share(0, 1), InvalidContinuation);
        assert_eq!(share(1, 0), InvalidContinuation);
        let bad = I::Owner {
            credit: -1,
            remaining: 0,
            present: true,
        };
        assert_eq!(decide(bad), InvalidContinuation);
    }
}
