//! Collection admission after any authentication and nonce checks. A
//! read error aborts the host transaction and must not become a missing row.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Read {
    Collector(bool),
    UnbuiltLease(bool),
    Electricity(i64),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    electricity_cost: i64,
    data_amount: i64,
    reads: Vec<Read>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    ReadCollector,
    ReadLease,
    ReadElectricity,
    InvalidPrefix,
    AgentNotFound,
    InvalidAmount { amount: i64 },
    PioneerLeaseEscrow,
    Insufficient { requested: i64, available: i64 },
    Collect,
}

pub fn decide(input: Input) -> Decision {
    let mut reads = input.reads.into_iter();
    let result = match reads.next() {
        None => Decision::ReadCollector,
        Some(Read::Collector(false)) => Decision::AgentNotFound,
        Some(Read::Collector(true)) if input.electricity_cost <= 0 => Decision::InvalidAmount {
            amount: input.electricity_cost,
        },
        Some(Read::Collector(true)) if input.data_amount <= 0 => Decision::InvalidAmount {
            amount: input.data_amount,
        },
        Some(Read::Collector(true)) => match reads.next() {
            None => Decision::ReadLease,
            Some(Read::UnbuiltLease(true)) => Decision::PioneerLeaseEscrow,
            Some(Read::UnbuiltLease(false)) => match reads.next() {
                None => Decision::ReadElectricity,
                Some(Read::Electricity(available)) if available < input.electricity_cost => {
                    Decision::Insufficient {
                        requested: input.electricity_cost,
                        available,
                    }
                }
                Some(Read::Electricity(_)) => Decision::Collect,
                _ => Decision::InvalidPrefix,
            },
            _ => Decision::InvalidPrefix,
        },
        _ => Decision::InvalidPrefix,
    };
    if reads.next().is_some() {
        return Decision::InvalidPrefix;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::Read::{Collector, Electricity, UnbuiltLease};
    use super::{Decision, Input, Read, decide};

    fn run(cost: i64, data: i64, reads: Vec<Read>) -> Decision {
        decide(Input {
            electricity_cost: cost,
            data_amount: data,
            reads,
        })
    }

    #[test]
    fn earlier_failures_take_priority() {
        assert_eq!(run(0, -1, vec![]), Decision::ReadCollector);
        assert_eq!(run(0, -1, vec![Collector(false)]), Decision::AgentNotFound);
        assert_eq!(
            run(0, -1, vec![Collector(true)]),
            Decision::InvalidAmount { amount: 0 }
        );
        assert_eq!(
            run(1, -1, vec![Collector(true)]),
            Decision::InvalidAmount { amount: -1 }
        );
        assert_eq!(
            run(1, 2, vec![Collector(true), UnbuiltLease(true)]),
            Decision::PioneerLeaseEscrow
        );
    }

    #[test]
    fn only_a_valid_prefix_can_request_the_next_read() {
        assert_eq!(run(1, 1, vec![Collector(true)]), Decision::ReadLease);
        assert_eq!(
            run(1, 1, vec![Collector(true), UnbuiltLease(false)]),
            Decision::ReadElectricity
        );
        assert_eq!(
            run(1, 1, vec![Collector(true), Electricity(2)]),
            Decision::InvalidPrefix
        );
        assert_eq!(
            run(0, 1, vec![Collector(true), UnbuiltLease(false)]),
            Decision::InvalidPrefix
        );
    }

    #[test]
    fn exact_balance_is_enough_even_at_the_integer_limit() {
        let check = |n| {
            run(
                i64::MAX,
                1,
                vec![Collector(true), UnbuiltLease(false), Electricity(n)],
            )
        };
        assert_eq!(check(i64::MAX), Decision::Collect);
        assert_eq!(
            check(-1),
            Decision::Insufficient {
                requested: i64::MAX,
                available: -1,
            }
        );
    }
}
