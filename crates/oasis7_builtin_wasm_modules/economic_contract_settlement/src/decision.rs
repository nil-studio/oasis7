//! Numeric writes after contract admission, or for a recorded settlement.
//! Bind one event, one clock and one paid overlay. Keep the original terms,
//! role IDs and resource kind for reads, diagnostics and atomic publication.
//! Never recalculate transfer, tax or rewards from the current policy.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Party {
    Creator,
    Counterparty,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
struct Window {
    #[serde(deserialize_with = "Option::deserialize")]
    started_at: Option<u64>,
    awarded: i64,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Read {
    Contract { found: bool, accepted: bool, service: bool },
    Operator { exists: bool },
    Balance {
        party: Party,
        #[serde(deserialize_with = "Option::deserialize")]
        value: Option<i64>,
    },
    Compared { equal: bool },
    Treasury { value: i64 },
    Reputation { party: Party, value: i64 },
    Window { party: Party, value: Window },
    FinalWork {},
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    now: u64,
    // Recorded event flag, or true from the admitted Paged Settle variant.
    success: bool,
    transfer: i64,
    tax: i64,
    reward_creator: i64,
    reward_counterparty: i64,
    reads: Vec<Read>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Writes {
    balance: Option<i64>,
    reputation: Option<i64>,
    window: Option<Window>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidPrefix,
    MissingContract,
    InvalidStatus,
    MissingOperator,
    ServiceUnavailable,
    SuccessRequired,
    InvalidTransfer,
    InvalidTax,
    DebitOverflow,
    MissingAgent { party: Party },
    DebitFailed { debit: i64, available: i64 },
    CreditOverflow,
    TreasuryOverflow,
    ReputationOverflow { party: Party },
    ReadContract,
    ReadOperator,
    ReadBalance { party: Party },
    CompareParties,
    ReadTreasury,
    ReadReputation { party: Party },
    ReadWindow { party: Party },
    ChargeFinalWork,
    Settle {
        creator: Writes,
        counterparty: Writes,
        treasury: i64,
        pair_settled_at: u64,
    },
}

type Reads = std::vec::IntoIter<Read>;
type Step<T> = Result<T, Decision>;

fn balance(reads: &mut Reads, party: Party) -> Step<i64> {
    use self::Decision::*;
    match reads.next() {
        None => Err(ReadBalance { party }),
        Some(Read::Balance { party: p, value }) if party == p => value.ok_or(MissingAgent { party }),
        _ => Err(InvalidPrefix),
    }
}

fn score(reads: &mut Reads, party: Party, delta: i64) -> Step<Option<i64>> {
    use self::Decision::*;
    if delta == 0 {
        return Ok(None);
    }
    match reads.next() {
        None => Err(ReadReputation { party }),
        Some(Read::Reputation { party: p, value }) if party == p => {
            value.checked_add(delta).map(Some).ok_or(ReputationOverflow { party })
        }
        _ => Err(InvalidPrefix),
    }
}

fn window(
    reads: &mut Reads,
    party: Party,
    delta: i64,
    previous: Option<Window>,
    now: u64,
) -> Step<Option<Window>> {
    use self::Decision::*;
    if delta <= 0 {
        return Ok(None);
    }
    let value = match previous {
        Some(value) => value,
        None => match reads.next() {
            None => return Err(ReadWindow { party }),
            Some(Read::Window { party: p, value }) if p == party => value,
            _ => return Err(InvalidPrefix),
        },
    };
    Ok(Some(if value.started_at.is_some_and(|t| now.saturating_sub(t) < 20) {
        Window { awarded: value.awarded.saturating_add(delta), ..value }
    } else {
        Window { started_at: Some(now), awarded: delta }
    }))
}

fn settle(i: Input, reads: &mut Reads) -> Step<Decision> {
    use self::{Decision::*, Party::*};
    let service = match reads.next() {
        None => return Err(ReadContract),
        Some(Read::Contract { found: false, .. }) => return Err(MissingContract),
        Some(Read::Contract { accepted: false, .. }) => return Err(InvalidStatus),
        Some(Read::Contract { service, .. }) => service,
        _ => return Err(InvalidPrefix),
    };
    match reads.next() {
        None => return Err(ReadOperator),
        Some(Read::Operator { exists: false }) => return Err(MissingOperator),
        Some(Read::Operator { exists: true }) => {}
        _ => return Err(InvalidPrefix),
    }
    if service {
        return Err(ServiceUnavailable);
    }
    if !i.success {
        return Err(SuccessRequired);
    }
    if i.transfer <= 0 {
        return Err(InvalidTransfer);
    }
    if i.tax < 0 {
        return Err(InvalidTax);
    }
    let debit = i.transfer.checked_add(i.tax).ok_or(DebitOverflow)?;
    let available = balance(reads, Creator)?;
    if available < debit {
        return Err(DebitFailed { debit, available });
    }
    let payer = available - debit;
    // Pay comparison work only after the debit is funded.
    let same = match reads.next() {
        None => return Err(CompareParties),
        Some(Read::Compared { equal }) => equal,
        _ => return Err(InvalidPrefix),
    };
    let base = if same { payer } else { balance(reads, Counterparty)? };
    let credit = base.checked_add(i.transfer).ok_or(CreditOverflow)?;
    let treasury = match reads.next() {
        None => return Err(ReadTreasury),
        Some(Read::Treasury { value }) => value.checked_add(i.tax).ok_or(TreasuryOverflow)?,
        _ => return Err(InvalidPrefix),
    };
    // Both scores read the old value. Only the second window observes the
    // first update on self-payment. Zero deltas must not erase a prior write.
    let a = score(reads, Creator, i.reward_creator)?;
    let b = score(reads, Counterparty, i.reward_counterparty)?;
    let first = window(reads, Creator, i.reward_creator, None, i.now)?;
    let prior = if same { first } else { None };
    let second = window(reads, Counterparty, i.reward_counterparty, prior, i.now)?;
    match reads.next() {
        None => return Err(ChargeFinalWork),
        Some(Read::FinalWork {}) => {}
        _ => return Err(InvalidPrefix),
    }
    Ok(Settle {
        creator: Writes {
            balance: Some(if same { credit } else { payer }),
            reputation: if same { b.or(a) } else { a },
            window: if same { second.or(first) } else { first },
        },
        counterparty: Writes {
            balance: (!same).then_some(credit),
            reputation: if same { None } else { b },
            window: if same { None } else { second },
        },
        treasury,
        pair_settled_at: i.now,
    })
}

pub fn decide(mut input: Input) -> Decision {
    let mut reads = std::mem::take(&mut input.reads).into_iter();
    let result = settle(input, &mut reads).unwrap_or_else(|pending| pending);
    if reads.next().is_some() {
        Decision::InvalidPrefix
    } else {
        result
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input, Party::*, Read::*, Writes, decide};

    fn input() -> Input {
        Input {
            now: 30,
            success: true,
            transfer: 10,
            tax: 2,
            reward_creator: 0,
            reward_counterparty: 0,
            reads: vec![
                Contract { found: true, accepted: true, service: false },
                Operator { exists: true },
                Balance { party: Creator, value: Some(17) },
            ],
        }
    }

    #[test]
    fn validate_in_replay_order() {
        let mut i = input();
        i.reads[0] = Contract { found: true, accepted: true, service: true };
        i.reads.truncate(2);
        i.reads[1] = Operator { exists: false };
        i.transfer = -1;
        assert_eq!(decide(i), MissingOperator);
        let mut i = input();
        i.reads.truncate(2);
        i.tax = i64::MAX;
        assert_eq!(decide(i), DebitOverflow);
    }

    #[test]
    fn debit_before_comparison_and_credit_before_treasury() {
        let mut i = input();
        i.transfer = 16;
        assert_eq!(decide(i), DebitFailed { debit: 18, available: 17 });
        assert_eq!(decide(input()), CompareParties);
        let mut i = input();
        i.reads.extend([
            Compared { equal: false },
            Balance { party: Counterparty, value: Some(i64::MAX) },
        ]);
        assert_eq!(decide(i), CreditOverflow);
        let mut i = input();
        i.reads.extend([Compared { equal: true }, Treasury { value: i64::MAX }]);
        assert_eq!(decide(i), TreasuryOverflow);
    }

    #[test]
    fn absent_agent_differs_from_a_signed_legacy_balance() {
        let other = |value| Balance { party: Counterparty, value };
        let mut i = input();
        i.reads.extend([Compared { equal: false }, other(None)]);
        assert_eq!(decide(i), MissingAgent { party: Counterparty });
        let mut i = input();
        i.reads.extend([
            Compared { equal: false },
            other(Some(-14)),
            Treasury { value: 0 },
            FinalWork {},
        ]);
        assert_eq!(decide(i), Settle {
            creator: Writes { balance: Some(5), reputation: None, window: None },
            counterparty: Writes { balance: Some(-4), reputation: None, window: None },
            treasury: 2,
            pair_settled_at: 30,
        });
    }

    #[test]
    fn same_party_overwrites_score_but_accumulates_the_window() {
        let mut i = input();
        i.reward_creator = 2;
        i.reward_counterparty = 3;
        i.reads.extend([
            Compared { equal: true },
            Treasury { value: 8 },
            Reputation { party: Creator, value: 10 },
            Reputation { party: Counterparty, value: 10 },
            Window {
                party: Creator,
                value: super::Window { started_at: Some(10), awarded: i64::MAX },
            },
            FinalWork {},
        ]);
        assert_eq!(decide(i), Settle {
            creator: Writes {
                balance: Some(15),
                reputation: Some(13),
                window: Some(super::Window { started_at: Some(30), awarded: 5 }),
            },
            counterparty: Writes { balance: None, reputation: None, window: None },
            treasury: 10,
            pair_settled_at: 30,
        });
    }

    #[test]
    fn negative_reward_does_not_open_a_window() {
        let mut i = input();
        i.reward_counterparty = -1;
        i.reads.extend([
            Compared { equal: true },
            Treasury { value: 0 },
            Reputation { party: Counterparty, value: 1 },
        ]);
        assert_eq!(decide(i), ChargeFinalWork);
    }

    #[test]
    fn checked_score_saturating_window_and_read_order() {
        let mut i = input();
        i.reward_creator = 1;
        i.reads.extend([
            Compared { equal: true },
            Treasury { value: 0 },
            Reputation { party: Creator, value: i64::MAX },
        ]);
        assert_eq!(decide(i), ReputationOverflow { party: Creator });
        let current = super::Window { started_at: Some(11), awarded: i64::MAX };
        let mut empty = Vec::new().into_iter();
        assert_eq!(super::window(&mut empty, Creator, 1, Some(current), 30), Ok(Some(current)));
        let mut i = input();
        i.reads.push(Treasury { value: 8 });
        assert_eq!(decide(i), InvalidPrefix);
    }

    #[test]
    fn recorded_failure_is_rejected_after_service_and_before_transfer() {
        let check = |service| {
            let mut i = input();
            i.success = false;
            i.transfer = 0;
            i.reads[0] = Contract { found: true, accepted: true, service };
            i.reads.truncate(2);
            decide(i)
        };
        assert_eq!(check(true), ServiceUnavailable);
        assert_eq!(check(false), SuccessRequired);
    }

    #[test]
    fn reject_extra_fields_on_work_receipts() {
        let bad = serde_json::json!({"kind":"final_work","amount":1});
        assert!(serde_json::from_value::<super::Read>(bad).is_err());
    }
}
