//! Paid reads and reservations stay with the caller. Evaluate only the
//! current service phase, without prefetching the next ledger or stack.
use serde::{Deserialize, Serialize};

const FULL: i64 = 1_000_000;
const REPAIR: i64 = 25_000;
const RECOVER: i128 = 700_000;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Request {
        parts: i64,
    },
    Reservation {
        reserved: bool,
    },
    Jobs {
        active: u64,
    },
    Pause {
        idle: bool,
    },
    Maintain {
        requested: i64,
        durability: i64,
        balances: Vec<i64>,
    },
    Recycle {
        amount: i64,
        durability: i64,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Ledger {
    Preferred,
    World,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Proceed,
    InvalidAmount,
    Reserved,
    Busy,
    NotIdle,
    Full,
    ReadPreferred,
    ReadWorld,
    InvalidPrefix,
    Insufficient {
        requested: i64,
        available: i64,
    },
    Repair {
        ledger: Ledger,
        parts: i64,
        durability: i64,
    },
    Recovery {
        amount: i64,
    },
}

fn maintain(requested: i64, durability: i64, balances: &[i64]) -> Decision {
    if requested <= 0 {
        return Decision::InvalidAmount;
    }
    let durability = durability.clamp(0, FULL);
    if durability == FULL {
        return Decision::Full;
    }
    let (ledger, available) = match balances {
        [] => return Decision::ReadPreferred,
        [first] if *first >= requested => (Ledger::Preferred, *first),
        [_] => return Decision::ReadWorld,
        [first, world] if *first < requested => (Ledger::World, *world),
        _ => return Decision::InvalidPrefix,
    };
    if available < requested {
        return Decision::Insufficient {
            requested,
            available,
        };
    }
    let target = durability
        .saturating_add(requested.saturating_mul(REPAIR))
        .min(FULL);
    // Positive request and durability below FULL guarantee a positive delta.
    let parts = (target - durability).saturating_add(REPAIR - 1) / REPAIR;
    Decision::Repair {
        ledger,
        parts,
        durability: target,
    }
}

pub fn decide(input: Input) -> Decision {
    match input {
        Input::Request { parts } if parts <= 0 => Decision::InvalidAmount,
        Input::Reservation { reserved: true } => Decision::Reserved,
        Input::Jobs { active } if active > 0 => Decision::Busy,
        Input::Pause { idle: false } => Decision::NotIdle,
        Input::Maintain {
            requested,
            durability,
            balances,
        } => maintain(requested, durability, &balances),
        Input::Recycle { amount, durability } => {
            let recovered = i128::from(amount.max(0))
                * RECOVER
                * i128::from(durability.clamp(0, FULL))
                / i128::from(FULL)
                / i128::from(FULL);
            Decision::Recovery {
                amount: recovered as i64,
            }
        }
        _ => Decision::Proceed,
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision, FULL, Input, Ledger, decide, maintain};

    #[test]
    fn phases_stop_before_later_reads() {
        assert_eq!(decide(Input::Request { parts: 0 }), Decision::InvalidAmount);
        assert_eq!(
            decide(Input::Reservation { reserved: true }),
            Decision::Reserved
        );
        assert_eq!(decide(Input::Jobs { active: 1 }), Decision::Busy);
        assert_eq!(decide(Input::Pause { idle: false }), Decision::NotIdle);
        assert_eq!(decide(Input::Pause { idle: true }), Decision::Proceed);
        assert_eq!(maintain(1, FULL, &[]), Decision::Full);
        assert_eq!(maintain(2, 0, &[]), Decision::ReadPreferred);
        assert_eq!(maintain(2, 0, &[1]), Decision::ReadWorld);
        assert_eq!(maintain(2, 0, &[2, 2]), Decision::InvalidPrefix);
    }

    #[test]
    fn do_not_combine_balances_or_bill_unused_parts() {
        assert_eq!(
            maintain(7, 990_000, &[6, 1]),
            Decision::Insufficient {
                requested: 7,
                available: 1,
            }
        );
        assert_eq!(
            maintain(7, 990_000, &[2, 7]),
            Decision::Repair {
                ledger: Ledger::World,
                parts: 1,
                durability: FULL,
            }
        );
        assert_eq!(
            maintain(i64::MAX, -1, &[i64::MAX]),
            Decision::Repair {
                ledger: Ledger::Preferred,
                parts: 40,
                durability: FULL,
            }
        );
    }

    #[test]
    fn recovery_rounds_down_per_stack() {
        for (amount, durability, expected) in [(11, 500_000, 3), (-1, FULL, 0), (1, FULL, 0)] {
            assert_eq!(
                decide(Input::Recycle { amount, durability }),
                Decision::Recovery { amount: expected }
            );
        }
    }
}
