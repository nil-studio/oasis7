//! Detached balances and bookkeeping for ordinary atomic exchange settlement.
use super::economic_contract_admission::{
    ContractRead, RewardWindow, SERVICE_UNAVAILABLE, SettleContract,
};
use crate::{EconomicContractFulfillmentKind, EconomicContractStatus, WorldTime};
use oasis7_agent_api::world_action::ResourceKind;
use std::fmt;

pub(super) trait SettlementRead<'a>: ContractRead<'a> {
    fn treasury(&mut self, kind: ResourceKind) -> Result<i64, Self::Error>;
    fn reputation(&mut self, id: &str) -> Result<i64, Self::Error>;
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct SettlementWrites<'a> {
    pub kind: ResourceKind,
    pub creator: PartyWrites<'a>,
    pub counterparty: PartyWrites<'a>,
    pub treasury: i64,
    pub pair_settled_at: WorldTime,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct PartyWrites<'a> {
    pub id: &'a str,
    pub balance: Option<i64>,
    pub reputation: Option<i64>,
    pub window: Option<RewardWindow>,
}

#[derive(Debug)]
pub(super) enum SettlementError<'a, E> {
    Source(E),
    MissingAgent(&'a str),
    Invalid(SettlementFailure<'a>),
}

#[derive(Debug)]
pub(super) enum SettlementFailure<'a> {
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

fn reputation<'a, R: SettlementRead<'a>>(
    role: &'static str,
    id: &'a str,
    delta: i64,
    read: &mut R,
) -> Result<Option<i64>, SettlementError<'a, R::Error>> {
    if delta == 0 {
        return Ok(None);
    }
    let current = read.reputation(id).map_err(SettlementError::Source)?;
    Ok(Some(current.checked_add(delta).ok_or(
        SettlementFailure::Reputation(role, id, current, delta),
    )?))
}

fn reward_window<'a, R: SettlementRead<'a>>(
    id: &'a str,
    previous: Option<RewardWindow>,
    delta: i64,
    now: WorldTime,
    read: &mut R,
) -> Result<Option<RewardWindow>, SettlementError<'a, R::Error>> {
    if delta <= 0 {
        return Ok(None);
    }
    let value = match previous {
        Some(value) => value,
        None => read.reward_window(id).map_err(SettlementError::Source)?,
    };
    Ok(Some(if value.is_current(now) {
        RewardWindow {
            started_at: value.started_at,
            awarded: value.awarded.saturating_add(delta),
        }
    } else {
        RewardWindow {
            started_at: Some(now),
            awarded: delta,
        }
    }))
}

/// The numeric half of the existing replay sequence. Installation must be
/// coupled to the contract row, material normalization and organization evidence.
pub(super) fn prepare_settlement<'a, R: SettlementRead<'a>>(
    request: SettleContract<'a>,
    now: WorldTime,
    read: &mut R,
) -> Result<SettlementWrites<'a>, SettlementError<'a, R::Error>> {
    use SettlementError::{MissingAgent, Source};
    use SettlementFailure::*;
    let contract = read
        .contract(request.id)
        .map_err(Source)?
        .ok_or(Contract(request.id))?;
    if contract.status != EconomicContractStatus::Accepted {
        return Err(Status(contract.status).into());
    }
    if !read.agent_exists(request.operator).map_err(Source)? {
        return Err(MissingAgent(request.operator));
    }
    let terms = contract.terms;
    if terms.fulfillment_kind == EconomicContractFulfillmentKind::Service {
        return Err(Service.into());
    }
    if request.transfer <= 0 {
        return Err(Transfer(request.transfer).into());
    }
    if request.tax < 0 {
        return Err(Tax(request.tax).into());
    }
    let debit = request
        .transfer
        .checked_add(request.tax)
        .ok_or(DebitOverflow(request.transfer, request.tax))?;
    let creator = terms.creator_agent_id.as_str();
    let counterparty = terms.counterparty_agent_id.as_str();
    let kind = terms.settlement_kind;
    let available = read
        .balance(creator, kind)
        .map_err(Source)?
        .ok_or(MissingAgent(creator))?;
    if available < debit {
        return Err(Debit(creator, kind, debit, available).into());
    }
    let payer_after = available - debit;
    read.work(1, creator.len()).map_err(Source)?;
    let same_party = creator == counterparty;
    let credit_base = if same_party {
        payer_after
    } else {
        read.balance(counterparty, kind)
            .map_err(Source)?
            .ok_or(MissingAgent(counterparty))?
    };
    let credit = credit_base.checked_add(request.transfer).ok_or(Credit(
        counterparty,
        kind,
        request.transfer,
    ))?;
    let treasury = read.treasury(kind).map_err(Source)?;
    let treasury =
        treasury
            .checked_add(request.tax)
            .ok_or(Treasury(kind, treasury, request.tax))?;
    let mut creator_reputation = reputation("creator", creator, request.reward_creator, read)?;
    let mut counterparty_reputation = reputation(
        "counterparty",
        counterparty,
        request.reward_counterparty,
        read,
    )?;
    let mut creator_window = reward_window(creator, None, request.reward_creator, now, read)?;
    let mut counterparty_window = reward_window(
        counterparty,
        if same_party { creator_window } else { None },
        request.reward_counterparty,
        now,
        read,
    )?;
    if same_party {
        // Native replay uses the original score for each party and overwrites
        // the creator score with the later counterparty score when present.
        // The reward window, however, reads the earlier update when it exists.
        creator_reputation = counterparty_reputation.take().or(creator_reputation);
        creator_window = counterparty_window.take().or(creator_window);
    }
    read.work(1, 0).map_err(Source)?;
    Ok(SettlementWrites {
        kind,
        treasury,
        pair_settled_at: now,
        creator: PartyWrites {
            id: creator,
            balance: Some(if same_party { credit } else { payer_after }),
            reputation: creator_reputation,
            window: creator_window,
        },
        counterparty: PartyWrites {
            id: counterparty,
            balance: (!same_party).then_some(credit),
            reputation: counterparty_reputation,
            window: counterparty_window,
        },
    })
}
