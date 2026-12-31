//! Post-authentication admission. The host owns request reconciliation,
//! grant validation, zero-debit rejection and atomic policy publication.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    settled: u64,
    reserved: u64,
    cap: u64,
    planned: u64,
    min_quantum: u64,
    input_sufficient: bool,
    limit: u64,
    spent: u64,
    quoted: u64,
    batches: u32,
    max_batches: u32,
    electricity: u64,
    cost: u64,
    floor: u64,
    loss_bps: u32,
    max_loss_bps: u32,
    durability_ppm: u32,
    min_durability_ppm: u32,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    ProgressOverflow,
    Completed { committed: u64 },
    BelowQuantum { minimum: u64, remaining: u64 },
    Reduce { minimum: u64, remaining: u64 },
    InputShort,
    BudgetExhausted { remaining: u64 },
    TooManyBatches,
    CannotPay,
    BelowFloor { after: u64 },
    TransitLoss,
    Durability,
    ReservationOverflow,
    Admit { next_reserved: u64 },
}

pub fn decide(i: Input) -> Decision {
    let Some(committed) = i.settled.checked_add(i.reserved) else {
        return Decision::ProgressOverflow;
    };
    if committed >= i.cap {
        return Decision::Completed { committed };
    }
    let remaining = i.cap - committed;
    if i.planned > remaining {
        let minimum = i.min_quantum.max(1);
        return if minimum > remaining {
            Decision::BelowQuantum { minimum, remaining }
        } else {
            Decision::Reduce { minimum, remaining }
        };
    }
    if !i.input_sufficient {
        return Decision::InputShort;
    }
    let remaining = i.limit.saturating_sub(i.spent);
    if i.spent > i.limit || i.quoted > remaining {
        return Decision::BudgetExhausted { remaining };
    }
    if i.batches > i.max_batches {
        return Decision::TooManyBatches;
    }
    let Some(after) = i.electricity.checked_sub(i.cost) else {
        return Decision::CannotPay;
    };
    if after < i.floor {
        return Decision::BelowFloor { after };
    }
    if i.loss_bps > i.max_loss_bps {
        return Decision::TransitLoss;
    }
    if i.durability_ppm < i.min_durability_ppm {
        return Decision::Durability;
    }
    match i.reserved.checked_add(i.planned) {
        Some(next_reserved) => Decision::Admit { next_reserved },
        None => Decision::ReservationOverflow,
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input, decide};

    fn exact() -> Input {
        Input {
            settled: 4,
            reserved: 3,
            cap: 10,
            planned: 3,
            min_quantum: 1,
            input_sufficient: true,
            limit: 8,
            spent: 6,
            quoted: 2,
            batches: 2,
            max_batches: 2,
            electricity: 9,
            cost: 4,
            floor: 5,
            loss_bps: 7,
            max_loss_bps: 7,
            durability_ppm: 6,
            min_durability_ppm: 6,
        }
    }

    #[test]
    fn progress_precedes_material_and_grant_checks() {
        let mut i = exact();
        i.input_sufficient = false;
        i.cap = 7;
        assert_eq!(decide(i), Completed { committed: 7 });
        let mut i = exact();
        i.settled = u64::MAX;
        assert_eq!(decide(i), ProgressOverflow);
        assert_eq!(decide(exact()), Admit { next_reserved: 6 });
    }

    #[test]
    fn only_an_excess_triggers_the_quantum_check() {
        let check = |planned, min_quantum| {
            decide(Input {
                planned,
                min_quantum,
                ..exact()
            })
        };
        assert_eq!(check(3, 4), Admit { next_reserved: 6 });
        assert_eq!(
            check(4, 0),
            Reduce {
                minimum: 1,
                remaining: 3
            }
        );
        assert_eq!(
            check(4, 4),
            BelowQuantum {
                minimum: 4,
                remaining: 3
            }
        );
    }

    #[test]
    fn first_failure_and_overdrawn_grant_even_at_zero_quote() {
        let mut i = exact();
        i.input_sufficient = false;
        i.spent = 9;
        assert_eq!(decide(i), InputShort);
        let mut i = exact();
        i.spent = 9;
        i.quoted = 0;
        assert_eq!(decide(i), BudgetExhausted { remaining: 0 });
        let mut i = exact();
        i.quoted = 3;
        i.batches = 3;
        assert_eq!(decide(i), BudgetExhausted { remaining: 2 });
    }

    #[test]
    fn ordered_guardrails_distinguish_underflow_from_floor() {
        let check = |batches, cost, loss_bps| {
            decide(Input {
                batches,
                cost,
                loss_bps,
                durability_ppm: 5,
                ..exact()
            })
        };
        assert_eq!(check(3, 10, 8), TooManyBatches);
        assert_eq!(check(2, 10, 8), CannotPay);
        assert_eq!(check(2, 9, 8), BelowFloor { after: 0 });
        assert_eq!(check(2, 4, 8), TransitLoss);
        assert_eq!(check(2, 4, 7), Durability);
    }
}
