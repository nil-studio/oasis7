//! Shared native decisions for ordinary economic contract actions.
pub use crate::world::event_processing::action_to_event_policy_contract_rejection::{
    Denial, MAX_STAKE, Rule,
};
use crate::{
    Action, EconomicContractFulfillmentKind, EconomicContractState, EconomicContractStatus,
    GameplayPolicyState, WorldState, WorldTime,
};
use oasis7_agent_api::world_action::ResourceKind;
use std::convert::Infallible;

const MAX_TAX_BPS: u16 = 10_000;
const PAIR_COOLDOWN: u64 = 5;
pub const REWARD_WINDOW: u64 = 20;
const REWARD_CAP: i64 = 24;
pub const SERVICE_UNAVAILABLE: &str =
    "service contracts unavailable: collateral/evidence/remedy not implemented";
pub const SUCCESS_REQUIRED: &str = "atomic exchange settlement requires success=true";
pub const SC32_PILOT_CUTOVER_OPEN_FROZEN: &str = "sc32_pilot_cutover_active: native OpenEconomicContract frozen; use governed SC-32 institution instance";

#[derive(Clone, Copy)]
pub struct ContractView<'a> {
    pub terms: &'a EconomicContractState,
    pub status: EconomicContractStatus,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RewardWindow {
    pub started_at: Option<WorldTime>,
    pub awarded: i64,
}
impl RewardWindow {
    pub fn is_current(self, now: WorldTime) -> bool {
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

pub trait ContractRead<'a> {
    type Error;

    fn sc32_new_open_frozen(&self) -> bool {
        false
    }
    fn work(&mut self, visits: u64, bytes: usize) -> Result<(), Self::Error>;
    fn agent_exists(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn pioneer_escrow(&mut self, id: &str) -> Result<bool, Self::Error>;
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
pub struct OpenContract<'a> {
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
    pub fn state(self) -> EconomicContractState {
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
pub struct SettleContract<'a> {
    pub id: &'a str,
    pub operator: &'a str,
    pub notes: &'a str,
    pub transfer: i64,
    pub tax: i64,
    pub reward_creator: i64,
    pub reward_counterparty: i64,
}

pub enum Decision<'a> {
    Open(OpenContract<'a>),
    Accept { id: &'a str, accepter: &'a str },
    Settle(SettleContract<'a>),
    Reject(Denial<'a>),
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
    if read.sc32_new_open_frozen() {
        return Ok(Rule::Fixed(SC32_PILOT_CUTOVER_OPEN_FROZEN).into());
    }
    if *input.fulfillment == EconomicContractFulfillmentKind::Service {
        return Ok(Rule::Fixed(SERVICE_UNAVAILABLE).into());
    }
    for id in [input.creator, input.counterparty] {
        if !read.agent_exists(id)? {
            return Ok(Decision::Reject(Denial::MissingAgent(id)));
        }
    }
    if read.pioneer_escrow(input.creator)? {
        return Ok(Rule::Fixed("pioneer_lease_escrow_requires_starter_factory_built").into());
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

type ContractLookup<'a> = Result<(&'a str, ContractView<'a>), Decision<'a>>;

fn existing<'a, R: ContractRead<'a>>(
    agent: &'a str,
    id: &'a str,
    read: &mut R,
) -> Result<ContractLookup<'a>, R::Error> {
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
    if read.pioneer_escrow(accepter)? {
        return Ok(Rule::Fixed("pioneer_lease_escrow_requires_starter_factory_built").into());
    }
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
    if read.pioneer_escrow(creator)? || read.pioneer_escrow(operator)? {
        return Ok(Rule::Fixed("pioneer_lease_escrow_requires_starter_factory_built").into());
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

pub fn decide<'a, R: ContractRead<'a>>(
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

pub struct HotContractRead<'a>(pub &'a WorldState);

impl<'a> ContractRead<'a> for HotContractRead<'a> {
    type Error = Infallible;
    fn work(&mut self, _: u64, _: usize) -> Result<(), Self::Error> {
        Ok(())
    }
    fn agent_exists(&mut self, id: &str) -> Result<bool, Self::Error> {
        Ok(self.0.agents.contains_key(id))
    }
    fn pioneer_escrow(&mut self, id: &str) -> Result<bool, Self::Error> {
        Ok(self.0.has_unbuilt_pioneer_lease(id))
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
        tax_bps(&self.0.gameplay_policy, kind)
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

pub fn tax_bps(policy: &GameplayPolicyState, kind: ResourceKind) -> u16 {
    match kind {
        ResourceKind::Electricity => policy
            .electricity_tax_bps
            .saturating_add(policy.power_trade_fee_bps)
            .min(MAX_TAX_BPS),
        ResourceKind::Data => policy.data_tax_bps,
    }
}

pub fn reward_window(state: &WorldState, id: &str) -> RewardWindow {
    RewardWindow {
        started_at: state.reputation_reward_window_started_at.get(id).copied(),
        awarded: state
            .reputation_reward_window_accumulated
            .get(id)
            .copied()
            .unwrap_or(0),
    }
}

pub struct HotContractReadWithSc32<'a> {
    pub state: &'a WorldState,
    pub sc32_new_open_frozen: bool,
}

impl<'a> HotContractReadWithSc32<'a> {
    pub const fn new(state: &'a WorldState, sc32_new_open_frozen: bool) -> Self {
        Self {
            state,
            sc32_new_open_frozen,
        }
    }
}

impl<'a> ContractRead<'a> for HotContractReadWithSc32<'a> {
    type Error = Infallible;

    fn sc32_new_open_frozen(&self) -> bool {
        self.sc32_new_open_frozen
    }
    fn work(&mut self, visits: u64, bytes: usize) -> Result<(), Self::Error> {
        HotContractRead(self.state).work(visits, bytes)
    }
    fn agent_exists(&mut self, id: &str) -> Result<bool, Self::Error> {
        HotContractRead(self.state).agent_exists(id)
    }
    fn pioneer_escrow(&mut self, id: &str) -> Result<bool, Self::Error> {
        HotContractRead(self.state).pioneer_escrow(id)
    }
    fn contract(&mut self, id: &str) -> Result<Option<ContractView<'a>>, Self::Error> {
        HotContractRead(self.state).contract(id)
    }
    fn blocked(&mut self, creator: &str, counterparty: &str) -> Result<bool, Self::Error> {
        HotContractRead(self.state).blocked(creator, counterparty)
    }
    fn active_count(&mut self, creator: &str) -> Result<usize, Self::Error> {
        HotContractRead(self.state).active_count(creator)
    }
    fn quota(&self) -> usize {
        HotContractRead(self.state).quota()
    }
    fn pair_last(
        &mut self,
        creator: &str,
        counterparty: &str,
    ) -> Result<Option<WorldTime>, Self::Error> {
        HotContractRead(self.state).pair_last(creator, counterparty)
    }
    fn data_permitted(&mut self, owner: &str, accessor: &str) -> Result<bool, Self::Error> {
        HotContractRead(self.state).data_permitted(owner, accessor)
    }
    fn tax_bps(&self, kind: ResourceKind) -> u16 {
        HotContractRead(self.state).tax_bps(kind)
    }
    fn balance(&mut self, id: &str, kind: ResourceKind) -> Result<Option<i64>, Self::Error> {
        HotContractRead(self.state).balance(id, kind)
    }
    fn reward_window(&mut self, id: &str) -> Result<RewardWindow, Self::Error> {
        HotContractRead(self.state).reward_window(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::institutions::economic_contract_settlement::{
        SettlementRead, prepare_settlement,
    };
    use oasis7_agent_api::world_action::GeoPos;
    use oasis7_world_state::{AgentCell, AgentState};

    struct TestSettlementRead<'a>(HotContractReadWithSc32<'a>);

    impl<'a> ContractRead<'a> for TestSettlementRead<'a> {
        type Error = Infallible;

        fn sc32_new_open_frozen(&self) -> bool {
            self.0.sc32_new_open_frozen()
        }
        fn work(&mut self, visits: u64, bytes: usize) -> Result<(), Self::Error> {
            self.0.work(visits, bytes)
        }
        fn agent_exists(&mut self, id: &str) -> Result<bool, Self::Error> {
            self.0.agent_exists(id)
        }
        fn pioneer_escrow(&mut self, id: &str) -> Result<bool, Self::Error> {
            self.0.pioneer_escrow(id)
        }
        fn contract(&mut self, id: &str) -> Result<Option<ContractView<'a>>, Self::Error> {
            self.0.contract(id)
        }
        fn blocked(&mut self, creator: &str, counterparty: &str) -> Result<bool, Self::Error> {
            self.0.blocked(creator, counterparty)
        }
        fn active_count(&mut self, creator: &str) -> Result<usize, Self::Error> {
            self.0.active_count(creator)
        }
        fn quota(&self) -> usize {
            self.0.quota()
        }
        fn pair_last(
            &mut self,
            creator: &str,
            counterparty: &str,
        ) -> Result<Option<WorldTime>, Self::Error> {
            self.0.pair_last(creator, counterparty)
        }
        fn data_permitted(&mut self, owner: &str, accessor: &str) -> Result<bool, Self::Error> {
            self.0.data_permitted(owner, accessor)
        }
        fn tax_bps(&self, kind: ResourceKind) -> u16 {
            self.0.tax_bps(kind)
        }
        fn balance(&mut self, id: &str, kind: ResourceKind) -> Result<Option<i64>, Self::Error> {
            self.0.balance(id, kind)
        }
        fn reward_window(&mut self, id: &str) -> Result<RewardWindow, Self::Error> {
            self.0.reward_window(id)
        }
    }

    impl<'a> SettlementRead<'a> for TestSettlementRead<'a> {
        fn treasury(&mut self, _kind: ResourceKind) -> Result<i64, Self::Error> {
            Ok(0)
        }
        fn reputation(&mut self, id: &str) -> Result<i64, Self::Error> {
            Ok(self.0.state.reputation_scores.get(id).copied().unwrap_or(0))
        }
    }

    fn fixture_world_state() -> WorldState {
        let mut state = WorldState {
            time: 10,
            ..Default::default()
        };
        for id in ["alice", "bob"] {
            let mut agent = AgentState::new(id, GeoPos::new(0, 0, 0));
            agent.resources.set(ResourceKind::Electricity, 500).unwrap();
            agent.resources.set(ResourceKind::Data, 200).unwrap();
            state.agents.insert(id.into(), AgentCell::new(agent, 10));
        }
        state
    }

    fn open_action(contract_id: &str, fulfillment: EconomicContractFulfillmentKind) -> Action {
        Action::OpenEconomicContract {
            creator_agent_id: "alice".into(),
            contract_id: contract_id.into(),
            counterparty_agent_id: "bob".into(),
            fulfillment_kind: fulfillment,
            settlement_kind: ResourceKind::Electricity,
            settlement_amount: 100,
            reputation_stake: 5,
            expires_at: 50,
            description: "corridor power delivery".into(),
        }
    }

    #[test]
    fn unfrozen_contract_read_admits_native_open_identically() {
        let state = fixture_world_state();
        let action = open_action(
            "c-unfrozen",
            EconomicContractFulfillmentKind::AtomicExchange,
        );

        let default_decision = decide(&action, state.time, &mut HotContractRead(&state))
            .unwrap()
            .expect("economic contract action");
        assert!(matches!(
            default_decision,
            Decision::Open(open) if open.id == "c-unfrozen" && open.amount == 100
        ));

        let explicit_unfrozen = decide(
            &action,
            state.time,
            &mut HotContractReadWithSc32::new(&state, false),
        )
        .unwrap()
        .expect("economic contract action");
        assert!(matches!(
            explicit_unfrozen,
            Decision::Open(open) if open.id == "c-unfrozen" && open.amount == 100
        ));
    }

    #[test]
    fn sc32_open_freeze_blocks_new_opens_while_draining_legacy_accept_and_settle() {
        let mut state = fixture_world_state();
        // Pre-H_act legacy contracts already present in WorldState.economic_contracts:
        // 1) `c-legacy-open` in `Open` status awaiting counterparty acceptance.
        let legacy_open = OpenContract {
            id: "c-legacy-open",
            creator: "alice",
            counterparty: "bob",
            fulfillment: &EconomicContractFulfillmentKind::AtomicExchange,
            kind: &ResourceKind::Electricity,
            amount: 80,
            stake: 4,
            expires_at: 60,
            description: "pre-activation open contract",
        }
        .state();
        state
            .economic_contracts
            .insert("c-legacy-open".into(), legacy_open);

        // 2) `c-legacy-accepted` in `Accepted` status awaiting settlement.
        let mut legacy_accepted = OpenContract {
            id: "c-legacy-accepted",
            creator: "alice",
            counterparty: "bob",
            fulfillment: &EconomicContractFulfillmentKind::AtomicExchange,
            kind: &ResourceKind::Electricity,
            amount: 120,
            stake: 6,
            expires_at: 60,
            description: "pre-activation accepted contract",
        }
        .state();
        legacy_accepted.status = EconomicContractStatus::Accepted;
        legacy_accepted.accepted_at = Some(9);
        state
            .economic_contracts
            .insert("c-legacy-accepted".into(), legacy_accepted);

        // Post-H_act: any new OpenEconomicContract (AtomicExchange or Service) must be blocked.
        for fulfillment in [
            EconomicContractFulfillmentKind::AtomicExchange,
            EconomicContractFulfillmentKind::Service,
        ] {
            let new_open = open_action("c-post-h-act", fulfillment);
            let decision = decide(
                &new_open,
                state.time,
                &mut HotContractReadWithSc32::new(&state, true),
            )
            .unwrap()
            .expect("economic contract action");
            match decision {
                Decision::Reject(Denial::Rule(rule)) => {
                    assert_eq!(rule.to_string(), SC32_PILOT_CUTOVER_OPEN_FROZEN);
                }
                _ => panic!("expected SC-32 cutover open-freeze rejection"),
            }
        }

        // Meanwhile, pre-H_act `c-legacy-open` MUST still be accepted cleanly (drain).
        let accept_action = Action::AcceptEconomicContract {
            accepter_agent_id: "bob".into(),
            contract_id: "c-legacy-open".into(),
        };
        let accept_decision = decide(
            &accept_action,
            state.time,
            &mut HotContractReadWithSc32::new(&state, true),
        )
        .unwrap()
        .expect("accept action");
        assert!(matches!(
            accept_decision,
            Decision::Accept {
                id: "c-legacy-open",
                accepter: "bob"
            }
        ));

        // And pre-H_act `c-legacy-accepted` MUST still settle cleanly with exact conservation.
        let settle_action = Action::SettleEconomicContract {
            operator_agent_id: "alice".into(),
            contract_id: "c-legacy-accepted".into(),
            success: true,
            notes: "legacy drain fulfillment completed".into(),
        };
        let settle_decision = decide(
            &settle_action,
            state.time,
            &mut HotContractReadWithSc32::new(&state, true),
        )
        .unwrap()
        .expect("settle action");
        let Decision::Settle(settle_req) = settle_decision else {
            panic!("expected legacy accepted contract settlement to succeed under drain");
        };
        assert_eq!(settle_req.id, "c-legacy-accepted");
        assert_eq!(settle_req.transfer, 120);

        let mut settlement_reader = TestSettlementRead(HotContractReadWithSc32::new(&state, true));
        let writes = prepare_settlement(settle_req, state.time, &mut settlement_reader)
            .expect("legacy settlement preparation must succeed under open-freeze");
        assert_eq!(
            writes.creator.balance,
            Some(500 - (settle_req.transfer + settle_req.tax))
        );
        assert_eq!(writes.counterparty.balance, Some(500 + settle_req.transfer));
        assert_eq!(writes.treasury, settle_req.tax);
    }
}
