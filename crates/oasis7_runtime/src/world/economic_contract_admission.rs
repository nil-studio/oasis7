//! Shared native decisions for ordinary economic contract actions.
use super::World;
use crate::{
    Action, ActionId, DomainEvent, EconomicContractFulfillmentKind, EconomicContractState,
    EconomicContractStatus, RejectReason, WorldEventBody, WorldState, WorldTime,
};
use oasis7_agent_api::world_action::ResourceKind;
use std::{convert::Infallible, fmt};

const MAX_STAKE: i64 = 10_000;
const MAX_TAX_BPS: u16 = 10_000;
const PAIR_COOLDOWN: u64 = 5;
pub(super) const REWARD_WINDOW: u64 = 20;
const REWARD_CAP: i64 = 24;
pub(super) const SERVICE_UNAVAILABLE: &str =
    "service contracts unavailable: collateral/evidence/remedy not implemented";
pub(super) const SUCCESS_REQUIRED: &str = "atomic exchange settlement requires success=true";

#[derive(Clone, Copy)]
pub(super) struct ContractView<'a> {
    pub terms: &'a EconomicContractState,
    pub status: EconomicContractStatus,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct RewardWindow {
    pub started_at: Option<WorldTime>,
    pub awarded: i64,
}
impl RewardWindow {
    pub(super) fn is_current(self, now: WorldTime) -> bool {
        self.started_at
            .is_some_and(|start| now.saturating_sub(start) < REWARD_WINDOW)
    }

    fn budget(self, now: WorldTime) -> i64 {
        if self.is_current(now) {
            REWARD_CAP.saturating_sub(self.awarded.max(0)).max(0)
        } else {
            REWARD_CAP
        }
    }
}

pub(super) trait ContractRead<'a> {
    type Error;

    fn work(&mut self, visits: u64, bytes: usize) -> Result<(), Self::Error>;
    fn agent_exists(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn contract(&mut self, id: &str) -> Result<Option<ContractView<'a>>, Self::Error>;
    fn blocked(&mut self, creator: &str, counterparty: &str) -> Result<bool, Self::Error>;
    fn active_count(&mut self, creator: &str) -> Result<usize, Self::Error>;
    fn quota(&self) -> usize;
    fn pair_last(
        &mut self,
        creator: &str,
        counterparty: &str,
    ) -> Result<Option<WorldTime>, Self::Error>;
    fn data_permitted(&mut self, owner: &str, accessor: &str) -> Result<bool, Self::Error>;
    fn tax_bps(&self, kind: ResourceKind) -> u16;
    fn balance(&mut self, id: &str, kind: ResourceKind) -> Result<Option<i64>, Self::Error>;
    fn reward_window(&mut self, id: &str) -> Result<RewardWindow, Self::Error>;
}

#[derive(Clone, Copy)]
pub(super) struct OpenContract<'a> {
    pub id: &'a str,
    pub creator: &'a str,
    pub counterparty: &'a str,
    pub fulfillment: &'a EconomicContractFulfillmentKind,
    pub kind: &'a ResourceKind,
    pub amount: i64,
    pub stake: i64,
    pub expires_at: WorldTime,
    pub description: &'a str,
}

impl OpenContract<'_> {
    pub(super) fn state(self) -> EconomicContractState {
        EconomicContractState {
            contract_id: self.id.into(),
            creator_agent_id: self.creator.into(),
            counterparty_agent_id: self.counterparty.into(),
            fulfillment_kind: *self.fulfillment,
            settlement_kind: *self.kind,
            settlement_amount: self.amount,
            reputation_stake: self.stake,
            expires_at: self.expires_at,
            description: self.description.into(),
            status: EconomicContractStatus::Open,
            accepted_at: None,
            settled_at: None,
            settlement_success: None,
            transfer_amount: 0,
            tax_amount: 0,
            settlement_notes: None,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct SettleContract<'a> {
    pub id: &'a str,
    pub operator: &'a str,
    pub notes: &'a str,
    pub transfer: i64,
    pub tax: i64,
    pub reward_creator: i64,
    pub reward_counterparty: i64,
}

pub(super) enum Decision<'a> {
    Open(OpenContract<'a>),
    Accept { id: &'a str, accepter: &'a str },
    Settle(SettleContract<'a>),
    Reject(Denial<'a>),
}

pub(super) enum Denial<'a> {
    MissingAgent(&'a str),
    InvalidAmount(i64),
    Insufficient {
        agent: &'a str,
        kind: ResourceKind,
        requested: i64,
        available: i64,
    },
    Rule(Rule<'a>),
}

pub(super) enum Rule<'a> {
    Fixed(&'static str),
    AlreadyExists(&'a str),
    MissingContract(&'a str),
    InvalidStake,
    Quota(&'a str),
    NotOpen(&'a str),
    Accepter(&'a str),
    Expired(WorldTime),
    NotAccepted(&'a str),
    PairCooldown(WorldTime),
    DataGrant(&'a str, &'a str),
}

impl fmt::Display for Rule<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fixed(text) => f.write_str(text),
            Self::AlreadyExists(id) => write!(f, "economic contract already exists: {id}"),
            Self::MissingContract(id) => write!(f, "economic contract not found: {id}"),
            Self::InvalidStake => write!(f, "reputation_stake must be within 1..={MAX_STAKE}"),
            Self::Quota(id) => write!(f, "economic contract quota exceeded for creator {id}"),
            Self::NotOpen(id) => write!(f, "economic contract is not open: {id}"),
            Self::Accepter(id) => write!(f, "contract accepter mismatch expected {id}"),
            Self::Expired(at) => write!(f, "economic contract has expired at {at}"),
            Self::NotAccepted(id) => write!(f, "economic contract status is not accepted: {id}"),
            Self::PairCooldown(at) => write!(
                f,
                "economic contract settlement denied: pair cooldown active until tick {at}"
            ),
            Self::DataGrant(owner, grantee) => write!(
                f,
                "economic contract data settlement denied: missing access grant owner={owner} grantee={grantee}"
            ),
        }
    }
}

impl<'a> From<Rule<'a>> for Decision<'a> {
    fn from(rule: Rule<'a>) -> Self {
        Self::Reject(Denial::Rule(rule))
    }
}

fn require_id(id: &str) -> Result<&str, Rule<'_>> {
    let id = id.trim();
    if id.is_empty() {
        return Err(Rule::Fixed("contract_id cannot be empty"));
    }
    Ok(id)
}

fn open<'a, R: ContractRead<'a>>(
    mut input: OpenContract<'a>,
    now: WorldTime,
    read: &mut R,
) -> Result<Decision<'a>, R::Error> {
    if *input.fulfillment == EconomicContractFulfillmentKind::Service {
        return Ok(Rule::Fixed(SERVICE_UNAVAILABLE).into());
    }
    for id in [input.creator, input.counterparty] {
        if !read.agent_exists(id)? {
            return Ok(Decision::Reject(Denial::MissingAgent(id)));
        }
    }
    read.work(1, input.creator.len())?;
    if input.creator == input.counterparty {
        return Ok(Rule::Fixed("economic contract requires distinct parties").into());
    }
    read.work(1, input.id.len())?;
    input.id = match require_id(input.id) {
        Ok(id) => id,
        Err(e) => return Ok(e.into()),
    };
    if read.contract(input.id)?.is_some() {
        return Ok(Rule::AlreadyExists(input.id).into());
    }
    if input.amount <= 0 {
        return Ok(Decision::Reject(Denial::InvalidAmount(input.amount)));
    }
    if !(1..=MAX_STAKE).contains(&input.stake) {
        return Ok(Rule::InvalidStake.into());
    }
    if input.expires_at <= now {
        return Ok(Rule::Fixed("expires_at must be greater than current world time").into());
    }
    read.work(1, input.description.len())?;
    input.description = input.description.trim();
    if input.description.is_empty() {
        return Ok(Rule::Fixed("economic contract description cannot be empty").into());
    }
    if read.blocked(input.creator, input.counterparty)? {
        return Ok(Rule::Fixed("economic contract blocked by gameplay policy").into());
    }
    if read.active_count(input.creator)? >= read.quota() {
        return Ok(Rule::Quota(input.creator).into());
    }
    Ok(Decision::Open(input))
}

fn existing<'a, R: ContractRead<'a>>(
    agent: &'a str,
    id: &'a str,
    read: &mut R,
) -> Result<Result<(&'a str, ContractView<'a>), Decision<'a>>, R::Error> {
    if !read.agent_exists(agent)? {
        return Ok(Err(Decision::Reject(Denial::MissingAgent(agent))));
    }
    read.work(1, id.len())?;
    let id = match require_id(id) {
        Ok(id) => id,
        Err(e) => return Ok(Err(e.into())),
    };
    Ok(read
        .contract(id)?
        .map(|contract| (id, contract))
        .ok_or_else(|| Rule::MissingContract(id).into()))
}

fn accept<'a, R: ContractRead<'a>>(
    id: &'a str,
    accepter: &'a str,
    now: WorldTime,
    read: &mut R,
) -> Result<Decision<'a>, R::Error> {
    let (id, contract) = match existing(accepter, id, read)? {
        Ok(value) => value,
        Err(e) => return Ok(e),
    };
    if contract.status != EconomicContractStatus::Open {
        return Ok(Rule::NotOpen(id).into());
    }
    read.work(1, accepter.len())?;
    if contract.terms.counterparty_agent_id != accepter {
        return Ok(Rule::Accepter(&contract.terms.counterparty_agent_id).into());
    }
    if now > contract.terms.expires_at {
        return Ok(Rule::Expired(contract.terms.expires_at).into());
    }
    Ok(Decision::Accept { id, accepter })
}

fn settle<'a, R: ContractRead<'a>>(
    id: &'a str,
    operator: &'a str,
    success: bool,
    notes: &'a str,
    now: WorldTime,
    read: &mut R,
) -> Result<Decision<'a>, R::Error> {
    let (id, contract) = match existing(operator, id, read)? {
        Ok(value) => value,
        Err(e) => return Ok(e),
    };
    if contract.status != EconomicContractStatus::Accepted {
        return Ok(Rule::NotAccepted(id).into());
    }
    let contract = contract.terms;
    if contract.fulfillment_kind == EconomicContractFulfillmentKind::Service {
        return Ok(Rule::Fixed(SERVICE_UNAVAILABLE).into());
    }
    if !success {
        return Ok(Rule::Fixed(SUCCESS_REQUIRED).into());
    }
    let creator = contract.creator_agent_id.as_str();
    let counterparty = contract.counterparty_agent_id.as_str();
    read.work(2, operator.len().saturating_mul(2))?;
    if operator != creator && operator != counterparty {
        return Ok(Rule::Fixed("settlement operator must belong to contract parties").into());
    }
    read.work(1, notes.len())?;
    let notes = notes.trim();
    if notes.is_empty() {
        return Ok(Rule::Fixed("economic contract settlement notes cannot be empty").into());
    }
    if let Some(ready) = read
        .pair_last(creator, counterparty)?
        .map(|time| time.saturating_add(PAIR_COOLDOWN))
        && now < ready
    {
        return Ok(Rule::PairCooldown(ready).into());
    }
    let kind = contract.settlement_kind;
    if kind == ResourceKind::Data && !read.data_permitted(creator, counterparty)? {
        return Ok(Rule::DataGrant(creator, counterparty).into());
    }
    let transfer = contract.settlement_amount;
    let tax = transfer
        .saturating_mul(i64::from(read.tax_bps(kind)))
        .saturating_div(10_000);
    let requested = transfer.saturating_add(tax);
    let available = read.balance(creator, kind)?.unwrap_or(0);
    if available < requested {
        return Ok(Decision::Reject(Denial::Insufficient {
            agent: creator,
            kind,
            requested,
            available,
        }));
    }
    let reward = transfer
        .saturating_div(10)
        .max(1)
        .min(contract.reputation_stake)
        .min(12);
    let reward_creator = reward.min(read.reward_window(creator)?.budget(now));
    let reward_counterparty = reward.min(read.reward_window(counterparty)?.budget(now));
    Ok(Decision::Settle(SettleContract {
        id,
        operator,
        notes,
        transfer,
        tax,
        reward_creator,
        reward_counterparty,
    }))
}

pub(super) fn decide<'a, R: ContractRead<'a>>(
    action: &'a Action,
    now: WorldTime,
    read: &mut R,
) -> Result<Option<Decision<'a>>, R::Error> {
    let result = match action {
        Action::OpenEconomicContract {
            creator_agent_id,
            contract_id,
            counterparty_agent_id,
            fulfillment_kind,
            settlement_kind,
            settlement_amount,
            reputation_stake,
            expires_at,
            description,
        } => open(
            OpenContract {
                id: contract_id,
                creator: creator_agent_id,
                counterparty: counterparty_agent_id,
                fulfillment: fulfillment_kind,
                kind: settlement_kind,
                amount: *settlement_amount,
                stake: *reputation_stake,
                expires_at: *expires_at,
                description,
            },
            now,
            read,
        )?,
        Action::AcceptEconomicContract {
            accepter_agent_id,
            contract_id,
        } => accept(contract_id, accepter_agent_id, now, read)?,
        Action::SettleEconomicContract {
            operator_agent_id,
            contract_id,
            success,
            notes,
        } => settle(contract_id, operator_agent_id, *success, notes, now, read)?,
        _ => return Ok(None),
    };
    Ok(Some(result))
}

struct HotContractRead<'a>(&'a WorldState);

impl<'a> ContractRead<'a> for HotContractRead<'a> {
    type Error = Infallible;
    fn work(&mut self, _: u64, _: usize) -> Result<(), Self::Error> {
        Ok(())
    }
    fn agent_exists(&mut self, id: &str) -> Result<bool, Self::Error> {
        Ok(self.0.agents.contains_key(id))
    }
    fn contract(&mut self, id: &str) -> Result<Option<ContractView<'a>>, Self::Error> {
        Ok(self.0.economic_contracts.get(id).map(|terms| ContractView {
            status: terms.status,
            terms,
        }))
    }
    fn blocked(&mut self, creator: &str, counterparty: &str) -> Result<bool, Self::Error> {
        Ok(self
            .0
            .gameplay_policy
            .blocked_agents
            .iter()
            .any(|id| id == creator || id == counterparty))
    }
    fn active_count(&mut self, creator: &str) -> Result<usize, Self::Error> {
        Ok(self
            .0
            .economic_contracts
            .values()
            .filter(|contract| {
                contract.creator_agent_id == creator
                    && matches!(
                        contract.status,
                        EconomicContractStatus::Open | EconomicContractStatus::Accepted
                    )
            })
            .count())
    }
    fn quota(&self) -> usize {
        usize::from(self.0.gameplay_policy.max_open_contracts_per_agent)
    }
    fn pair_last(
        &mut self,
        creator: &str,
        counterparty: &str,
    ) -> Result<Option<WorldTime>, Self::Error> {
        Ok(self
            .0
            .contract_pair_last_success_settled_at
            .get(&WorldState::economic_contract_pair_key(
                creator,
                counterparty,
            ))
            .copied())
    }
    fn data_permitted(&mut self, owner: &str, accessor: &str) -> Result<bool, Self::Error> {
        Ok(self.0.has_data_access_permission(owner, accessor))
    }
    fn tax_bps(&self, kind: ResourceKind) -> u16 {
        tax_bps(self.0, kind)
    }
    fn balance(&mut self, id: &str, kind: ResourceKind) -> Result<Option<i64>, Self::Error> {
        Ok(self
            .0
            .agents
            .get(id)
            .map(|agent| agent.state.resources.get(kind)))
    }
    fn reward_window(&mut self, id: &str) -> Result<RewardWindow, Self::Error> {
        Ok(reward_window(self.0, id))
    }
}

pub(super) fn tax_bps(state: &WorldState, kind: ResourceKind) -> u16 {
    let policy = &state.gameplay_policy;
    match kind {
        ResourceKind::Electricity => policy
            .electricity_tax_bps
            .saturating_add(policy.power_trade_fee_bps)
            .min(MAX_TAX_BPS),
        ResourceKind::Data => policy.data_tax_bps,
    }
}

pub(super) fn reward_window(state: &WorldState, id: &str) -> RewardWindow {
    RewardWindow {
        started_at: state.reputation_reward_window_started_at.get(id).copied(),
        awarded: state
            .reputation_reward_window_accumulated
            .get(id)
            .copied()
            .unwrap_or(0),
    }
}

impl World {
    pub(super) fn action_to_event_policy_economic_contract(
        &self,
        action_id: ActionId,
        action: &Action,
    ) -> WorldEventBody {
        let outcome = decide(action, self.state.time, &mut HotContractRead(&self.state))
            .unwrap()
            .expect("economic contract dispatch");
        WorldEventBody::Domain(match outcome {
            Decision::Open(input) => DomainEvent::EconomicContractOpened {
                creator_agent_id: input.creator.into(),
                contract_id: input.id.into(),
                counterparty_agent_id: input.counterparty.into(),
                fulfillment_kind: *input.fulfillment,
                settlement_kind: *input.kind,
                settlement_amount: input.amount,
                reputation_stake: input.stake,
                expires_at: input.expires_at,
                description: input.description.into(),
            },
            Decision::Accept { id, accepter } => DomainEvent::EconomicContractAccepted {
                accepter_agent_id: accepter.into(),
                contract_id: id.into(),
            },
            Decision::Settle(input) => DomainEvent::EconomicContractSettled {
                operator_agent_id: input.operator.into(),
                contract_id: input.id.into(),
                world_binding: self.world_rule_binding(),
                success: true,
                transfer_amount: input.transfer,
                tax_amount: input.tax,
                notes: input.notes.into(),
                creator_reputation_delta: input.reward_creator,
                counterparty_reputation_delta: input.reward_counterparty,
            },
            Decision::Reject(reason) => DomainEvent::ActionRejected {
                action_id,
                reason: match reason {
                    Denial::MissingAgent(id) => RejectReason::AgentNotFound {
                        agent_id: id.into(),
                    },
                    Denial::InvalidAmount(amount) => RejectReason::InvalidAmount { amount },
                    Denial::Insufficient {
                        agent,
                        kind,
                        requested,
                        available,
                    } => RejectReason::InsufficientResource {
                        agent_id: agent.into(),
                        kind,
                        requested,
                        available,
                    },
                    Denial::Rule(note) => RejectReason::RuleDenied {
                        notes: vec![note.to_string()],
                    },
                },
            },
        })
    }
}
