//! Detached balances and bookkeeping for ordinary atomic exchange settlement.
use super::economic_contract_admission::{ContractRead, RewardWindow, SettleContract};
use crate::{EconomicContractFulfillmentKind, EconomicContractStatus, WorldTime};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_world_state::world::economic_contract_publication::exchange::prepare_exchange;
pub use oasis7_world_state::world::economic_contract_publication::exchange::{
    SettlementError, SettlementFailure,
};

pub trait SettlementRead<'a>: ContractRead<'a> {
    fn treasury(&mut self, kind: ResourceKind) -> Result<i64, Self::Error>;
    fn reputation(&mut self, id: &str) -> Result<i64, Self::Error>;
}

#[derive(Debug, PartialEq, Eq)]
pub struct SettlementWrites<'a> {
    pub kind: ResourceKind,
    pub creator: PartyWrites<'a>,
    pub counterparty: PartyWrites<'a>,
    pub treasury: i64,
    pub pair_settled_at: WorldTime,
}

#[derive(Debug, PartialEq, Eq)]
pub struct PartyWrites<'a> {
    pub id: &'a str,
    pub balance: Option<i64>,
    pub reputation: Option<i64>,
    pub window: Option<RewardWindow>,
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
pub fn prepare_settlement<'a, R: SettlementRead<'a>>(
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
    let balances = prepare_exchange(
        terms,
        request.transfer,
        request.tax,
        read,
        |r, id, kind| r.balance(id, kind),
        |r, bytes| r.work(1, bytes),
        |r, kind| r.treasury(kind),
    )?;
    let creator = terms.creator_agent_id.as_str();
    let counterparty = terms.counterparty_agent_id.as_str();
    let kind = terms.settlement_kind;
    let same_party = balances.counterparty.is_none();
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
        treasury: balances.treasury,
        pair_settled_at: now,
        creator: PartyWrites {
            id: creator,
            balance: Some(balances.creator),
            reputation: creator_reputation,
            window: creator_window,
        },
        counterparty: PartyWrites {
            id: counterparty,
            balance: balances.counterparty,
            reputation: counterparty_reputation,
            window: counterparty_window,
        },
    })
}
