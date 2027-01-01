//! Balance proposal for ordinary and authenticated collection after the host
//! resolves both stocks. Admission and event replay keep their own preconditions.
//! The host independently verifies the pair before installing either balance.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    electricity: i64,
    data: i64,
    electricity_cost: i64,
    data_amount: i64,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    NegativeElectricityCost { amount: i64 },
    InsufficientElectricity { requested: i64, available: i64 },
    NegativeDataCredit { amount: i64 },
    DataOverflow { current: i64, delta: i64 },
    Settled { electricity: i64, data: i64 },
}

pub fn decide(input: Input) -> Decision {
    let cost = input.electricity_cost;
    if cost < 0 {
        return Decision::NegativeElectricityCost { amount: cost };
    }
    if input.electricity < cost {
        return Decision::InsufficientElectricity {
            requested: cost,
            available: input.electricity,
        };
    }
    let electricity = input.electricity - cost;

    let delta = input.data_amount;
    if delta < 0 {
        return Decision::NegativeDataCredit { amount: delta };
    }
    let Some(data) = input.data.checked_add(delta) else {
        return Decision::DataOverflow {
            current: input.data,
            delta,
        };
    };
    // Decoded legacy stocks can be negative. A credit may repair them.
    if data < 0 {
        return Decision::NegativeDataCredit { amount: data };
    }
    Decision::Settled { electricity, data }
}

#[cfg(test)]
mod tests {
    use super::{Decision, Input, decide};

    fn settle(electricity: i64, data: i64, electricity_cost: i64, data_amount: i64) -> Decision {
        decide(Input {
            electricity,
            data,
            electricity_cost,
            data_amount,
        })
    }

    #[test]
    fn spends_power_and_accumulates_data_on_the_supplied_frame() {
        assert_eq!(
            settle(8, 7, 3, 4),
            Decision::Settled {
                electricity: 5,
                data: 11,
            }
        );
    }

    #[test]
    fn negative_cost_precedes_insufficiency_and_invalid_credit() {
        assert_eq!(
            settle(i64::MIN, 0, -1, -2),
            Decision::NegativeElectricityCost { amount: -1 }
        );
    }

    #[test]
    fn insufficient_power_precedes_overflow_even_on_legacy_stocks() {
        for available in [i64::MIN, -1, 0, 1] {
            assert_eq!(
                settle(available, i64::MAX, 2, 3),
                Decision::InsufficientElectricity {
                    requested: 2,
                    available,
                }
            );
        }
    }

    #[test]
    fn overflowing_credit_returns_no_partial_debit() {
        assert_eq!(
            settle(2, i64::MAX, 2, 3),
            Decision::DataOverflow {
                current: i64::MAX,
                delta: 3,
            }
        );
    }

    #[test]
    fn exact_integer_limits_are_representable() {
        assert_eq!(
            settle(i64::MAX, 0, i64::MAX, i64::MAX),
            Decision::Settled {
                electricity: 0,
                data: i64::MAX,
            }
        );
    }

    #[test]
    fn negative_credit_reports_the_delta_before_addition() {
        assert_eq!(
            settle(2, i64::MIN, 1, -3),
            Decision::NegativeDataCredit { amount: -3 }
        );
    }

    #[test]
    fn incomplete_repair_reports_the_resulting_balance() {
        assert_eq!(
            settle(2, i64::MIN, 1, i64::MAX),
            Decision::NegativeDataCredit { amount: -1 }
        );
    }

    #[test]
    fn zero_entries_are_left_for_the_host_to_remove() {
        assert_eq!(
            settle(2, -3, 2, 3),
            Decision::Settled {
                electricity: 0,
                data: 0,
            }
        );
    }

    #[test]
    fn zero_deltas_obey_balance_rules_without_repeating_admission() {
        assert_eq!(
            settle(4, 7, 0, 0),
            Decision::Settled {
                electricity: 4,
                data: 7,
            }
        );
        assert_eq!(
            settle(4, -2, 0, 0),
            Decision::NegativeDataCredit { amount: -2 }
        );
    }
}
