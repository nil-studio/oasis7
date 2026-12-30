//! Fixed-order arithmetic for an admitted atomic exchange or a recorded settlement.
//! Callers own lifecycle validation, read budgets, reputation and atomic installation.
use super::{EconomicContractState, EconomicContractStatus, ResourceKind};
use std::fmt;

pub const SERVICE_UNAVAILABLE: &str =
    "service contracts unavailable: collateral/evidence/remedy not implemented";
pub const SUCCESS_REQUIRED: &str = "atomic exchange settlement requires success=true";

#[derive(Debug)]
pub enum SettlementError<'a, E> {
    Source(E),
    MissingAgent(&'a str),
    Invalid(SettlementFailure<'a>),
}

#[derive(Debug)]
pub enum SettlementFailure<'a> {
    Contract(&'a str),
    Status(EconomicContractStatus),
    Service,
    Transfer(i64),
    Tax(i64),
    DebitOverflow(i64, i64),
    Debit(&'a str, ResourceKind, i64, i64),
    Credit(&'a str, ResourceKind, i64),
    Treasury(ResourceKind, i64, i64),
    Reputation(&'static str, &'a str, i64, i64),
}

impl fmt::Display for SettlementFailure<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Contract(id) => write!(out, "economic contract not found: {id}"),
            Self::Status(status) => write!(
                out,
                "economic contract status invalid for settlement: {status:?}"
            ),
            Self::Service => out.write_str(SERVICE_UNAVAILABLE),
            Self::Transfer(amount) => write!(
                out,
                "economic contract settlement transfer must be > 0, got {amount}"
            ),
            Self::Tax(amount) => write!(
                out,
                "economic contract settlement tax must be >= 0, got {amount}"
            ),
            Self::DebitOverflow(transfer, tax) => write!(
                out,
                "economic contract settlement debit overflow transfer={transfer} tax={tax}"
            ),
            Self::Debit(agent, kind, amount, available) => write!(
                out,
                "economic contract settlement debit failed agent={agent} kind={kind:?} amount={amount} available={available}"
            ),
            Self::Credit(agent, kind, amount) => write!(
                out,
                "economic contract settlement credit failed agent={agent} kind={kind:?} amount={amount} overflow"
            ),
            Self::Treasury(kind, current, delta) => write!(
                out,
                "economic contract settlement treasury overflow kind={kind:?} current={current} delta={delta}"
            ),
            Self::Reputation(role, agent, current, delta) => write!(
                out,
                "{role} reputation overflow agent={agent} current={current} delta={delta}"
            ),
        }
    }
}

impl<'a, E> From<SettlementFailure<'a>> for SettlementError<'a, E> {
    fn from(value: SettlementFailure<'a>) -> Self {
        Self::Invalid(value)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct ExchangeBalances {
    pub creator: i64,
    /// A historical self-payment has one net write and no second stock read.
    pub counterparty: Option<i64>,
    pub treasury: i64,
}

/// Use the recorded transfer and tax, even if the current policy differs.
/// The paged caller charges for the identity comparison only after a funded debit.
pub fn prepare_exchange<'a, R, E>(
    terms: &'a EconomicContractState,
    transfer: i64,
    tax: i64,
    read: &mut R,
    mut balance: impl FnMut(&mut R, &'a str, ResourceKind) -> Result<Option<i64>, E>,
    compare_work: impl FnOnce(&mut R, usize) -> Result<(), E>,
    treasury: impl FnOnce(&mut R, ResourceKind) -> Result<i64, E>,
) -> Result<ExchangeBalances, SettlementError<'a, E>> {
    use SettlementError::{MissingAgent, Source};
    use SettlementFailure::*;
    if transfer <= 0 {
        return Err(Transfer(transfer).into());
    }
    if tax < 0 {
        return Err(Tax(tax).into());
    }
    let debit = transfer
        .checked_add(tax)
        .ok_or(DebitOverflow(transfer, tax))?;
    let creator = terms.creator_agent_id.as_str();
    let counterparty = terms.counterparty_agent_id.as_str();
    let kind = terms.settlement_kind;
    let available = balance(read, creator, kind)
        .map_err(Source)?
        .ok_or(MissingAgent(creator))?;
    if available < debit {
        return Err(Debit(creator, kind, debit, available).into());
    }
    let payer_after = available - debit;
    compare_work(read, creator.len()).map_err(Source)?;
    let same_party = creator == counterparty;
    let credit_base = if same_party {
        payer_after
    } else {
        balance(read, counterparty, kind)
            .map_err(Source)?
            .ok_or(MissingAgent(counterparty))?
    };
    // Legacy negative balances are valid inputs to this checked addition.
    let credit = credit_base
        .checked_add(transfer)
        .ok_or(Credit(counterparty, kind, transfer))?;
    let current = treasury(read, kind).map_err(Source)?;
    let treasury = current
        .checked_add(tax)
        .ok_or(Treasury(kind, current, tax))?;
    Ok(ExchangeBalances {
        creator: if same_party { credit } else { payer_after },
        counterparty: (!same_party).then_some(credit),
        treasury,
    })
}

#[cfg(test)]
#[path = "../../tests/unit/economic_contract_exchange_tests.rs"]
mod tests;
