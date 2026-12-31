//! Proposal identity, authorization and final ledger validation belong
//! to the host. The guest evaluates distribution eligibility in read order.
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Proposal {
    Missing,
    Approved,
    Applied,
    Other,
}

#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    account_id: String,
    amount: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Read {
    Distributed(bool),
    Balance(Option<String>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    has_genesis: bool,
    proposal_id: u64,
    proposal: Proposal,
    distribution_id: String,
    bucket_id: String,
    distributions: Vec<Item>,
    reads: Vec<Read>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidPrefix,
    InvalidEncoding,
    MissingGenesis,
    ZeroProposal,
    MissingProposal,
    IneligibleProposal,
    EmptyId,
    ReadDistribution {
        distribution_id: String,
    },
    AlreadyDistributed,
    UnsupportedBucket,
    EmptyList,
    EmptyAccount {
        index: usize,
    },
    ZeroAmount {
        index: usize,
    },
    Duplicate {
        index: usize,
    },
    Overflow,
    ReadBalance {
        bucket_id: String,
    },
    Insufficient {
        balance: String,
        total: String,
    },
    Distribute {
        distribution_id: String,
        bucket_id: String,
        total: String,
        distributions: Vec<Item>,
    },
}

fn amount(value: &str) -> Option<u128> {
    if value.len() > 39 || (value.len() > 1 && value.starts_with('0')) {
        return None;
    }
    if !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

fn evaluate(input: &Input, reads: &mut std::slice::Iter<'_, Read>) -> Decision {
    if !input.has_genesis {
        return Decision::MissingGenesis;
    }
    if input.proposal_id == 0 {
        return Decision::ZeroProposal;
    }
    match input.proposal {
        Proposal::Missing => return Decision::MissingProposal,
        Proposal::Other => return Decision::IneligibleProposal,
        Proposal::Approved | Proposal::Applied => {}
    }
    let id = input.distribution_id.trim();
    if id.is_empty() {
        return Decision::EmptyId;
    }
    match reads.next() {
        None => return Decision::ReadDistribution { distribution_id: id.into() },
        Some(Read::Distributed(true)) => return Decision::AlreadyDistributed,
        Some(Read::Distributed(false)) => {}
        _ => return Decision::InvalidPrefix,
    }
    let bucket = input.bucket_id.trim();
    if !matches!(bucket, "staking_reward_pool" | "ecosystem_pool" | "security_reserve") {
        return Decision::UnsupportedBucket;
    }
    if input.distributions.is_empty() {
        return Decision::EmptyList;
    }
    let mut accounts = BTreeSet::new();
    let mut total = 0_u128;
    for (index, item) in input.distributions.iter().enumerate() {
        let account = item.account_id.trim();
        if account.is_empty() {
            return Decision::EmptyAccount { index };
        }
        let Some(value) = amount(&item.amount) else {
            return Decision::InvalidEncoding;
        };
        if value == 0 {
            return Decision::ZeroAmount { index };
        }
        if !accounts.insert(account) {
            return Decision::Duplicate { index };
        }
        let Some(sum) = total.checked_add(value) else {
            return Decision::Overflow;
        };
        total = sum;
    }
    let balance = match reads.next() {
        None => return Decision::ReadBalance { bucket_id: bucket.into() },
        Some(Read::Balance(None)) => 0,
        Some(Read::Balance(Some(value))) => match amount(value) {
            Some(n) => n,
            None => return Decision::InvalidEncoding,
        },
        _ => return Decision::InvalidPrefix,
    };
    if balance < total {
        return Decision::Insufficient {
            balance: balance.to_string(),
            total: total.to_string(),
        };
    }
    Decision::Distribute {
        distribution_id: id.into(),
        bucket_id: bucket.into(),
        total: total.to_string(),
        distributions: input.distributions.iter().map(|item| Item {
            account_id: item.account_id.trim().into(),
            amount: item.amount.clone(),
        }).collect(),
    }
}

pub fn decide(input: Input) -> Decision {
    let mut reads = input.reads.iter();
    let result = evaluate(&input, &mut reads);
    if reads.next().is_some() {
        return Decision::InvalidPrefix;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::Read::{Balance, Distributed};
    use super::{Decision, Input, Item, Proposal, Read, decide};

    fn item(id: &str, amount: &str) -> Item {
        Item {
            account_id: id.into(),
            amount: amount.into(),
        }
    }

    fn sample(distributions: Vec<Item>, reads: Vec<Read>) -> Input {
        Input {
            has_genesis: true,
            proposal_id: 1,
            proposal: Proposal::Applied,
            distribution_id: " d ".into(),
            bucket_id: " ecosystem_pool ".into(),
            distributions,
            reads,
        }
    }

    #[test]
    fn no_bucket_read_before_authorization_and_deduplication() {
        let mut request = sample(vec![], vec![]);
        request.proposal = Proposal::Other;
        assert_eq!(decide(request), Decision::IneligibleProposal);
        assert_eq!(
            decide(sample(vec![], vec![])),
            Decision::ReadDistribution { distribution_id: "d".into() }
        );
        assert_eq!(
            decide(sample(vec![], vec![Distributed(true)])),
            Decision::AlreadyDistributed
        );
        let mut request = sample(vec![], vec![Distributed(false)]);
        request.bucket_id = "node_service_reward_pool".into();
        assert_eq!(decide(request), Decision::UnsupportedBucket);
        assert_eq!(
            decide(sample(vec![], vec![Distributed(false), Balance(None)])),
            Decision::InvalidPrefix
        );
    }

    #[test]
    fn reject_in_original_order_without_wrapping_or_saturating() {
        let check = |row| {
            let rows = vec![item("x", &u128::MAX.to_string()), row];
            decide(sample(rows, vec![Distributed(false)]))
        };
        assert_eq!(check(item("x", "0")), Decision::ZeroAmount { index: 1 });
        assert_eq!(check(item(" x", "1")), Decision::Duplicate { index: 1 });
        assert_eq!(check(item("y", "1")), Decision::Overflow);
        assert_eq!(check(item("y", "01")), Decision::InvalidEncoding);
    }

    #[test]
    fn absent_bucket_is_zero_and_exact_balance_preserves_order() {
        let run = |balance| {
            decide(sample(
                vec![item(" z", "1"), item("a ", "2")],
                vec![Distributed(false), Balance(balance)],
            ))
        };
        assert_eq!(
            run(None),
            Decision::Insufficient { balance: "0".into(), total: "3".into() }
        );
        assert_eq!(
            run(Some("3".into())),
            Decision::Distribute {
                distribution_id: "d".into(),
                bucket_id: "ecosystem_pool".into(),
                total: "3".into(),
                distributions: vec![item("z", "1"), item("a", "2")],
            }
        );
    }
}
