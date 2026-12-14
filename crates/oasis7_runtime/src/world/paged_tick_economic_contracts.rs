//! Latest ordinary economic contracts and detached settlement preparation.
use super::super::{Admitted, Update};
use super::{
    FrontData, PublishedActionResult, TickFrame,
    agents::{AgentRows, PreparedBuildActor, pay_lookup},
    build_factory::MapGrowth,
    materials::PreparedBuildMaterials,
    rule_settlement::{RuleActionOrigin, SettledRuleAction},
};
use crate::world::{
    capability_authorization_command_stage::{
        TrustedCommandStage,
        module_charge::{ContractActorStockSource, NativeActorStock, PreparedNativeActorStocks},
    },
    economic_contract_admission::{
        self as admission, ContractRead, ContractView, Decision, Denial, OpenContract,
        RewardWindow, Rule, SettleContract,
    },
    economic_contract_settlement::{self, SettlementError, SettlementRead, SettlementWrites},
    effect_event_stage::StageError,
    paged_actions::PagedActionError,
    paid_diagnostic,
};
use crate::{
    Action, ActionEnvelope, ActionId, CausedBy, DomainEvent, EconomicContractState, EconomicContractStatus,
    MaterialLedgerId, RejectReason, WorldError, WorldState, WorldTime,
};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_formal_protocol::{
    incremental_execution::PreparedGuard,
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation, ReservedValue};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, DomainEventParts, OwnedTickDomainEvent, RejectReasonParts, TickEventMeta,
    TickTextList,
};
use oasis7_world_state::state::CommandAgentResourceUpdate;
use oasis7_world_state::world_rules::{
    OrganizationActivityStage, OwnedOrganizationAtomicSettlementDelta,
};
use std::{collections::BTreeMap, mem::size_of};

#[path = "paged_tick_contract_economy.rs"]
mod economy;
use economy::{ContractEconomy, PreparedEconomy, pair_key};
#[path = "paged_tick_contract_organization.rs"]
mod contract_organization;
use contract_organization::ContractOrganizationSource;
pub(super) use contract_organization::PriorObservations;

type Result<T> = std::result::Result<T, PagedActionError>;
const CAPACITY: &str = "tick economic contract capacity or source pool";
fn invalid() -> PagedActionError {
    PagedActionError::Invalid(CAPACITY)
}

pub(super) struct EconomicContractRejection<'a> {
    front: &'a FrontData,
    reason: &'a RejectReason,
}

impl<'a> EconomicContractRejection<'a> {
    pub(super) fn reason_for(&self, front: &FrontData) -> Option<&'a RejectReason> {
        std::ptr::eq(self.front, front).then_some(self.reason)
    }
}

#[derive(Default)]
struct ContractPatch {
    open_or_accepted: Option<ReservedValue<EconomicContractState>>,
    terminal: Option<TerminalContract>,
}

struct TerminalContract {
    row: ReservedValue<EconomicContractState>,
    evidence: Option<OwnedOrganizationAtomicSettlementDelta>,
    observation_ordinal: Option<usize>,
    organization_position: usize,
    prior_organization_edits: bool,
}

pub(super) struct ContractRows<'a> {
    base: &'a WorldState,
    patches: BTreeMap<String, Update<ContractPatch>>,
    nodes: Option<MemoryReservation>,
    economy: ContractEconomy,
    observation_count: usize,
    pool: MemoryBudget,
}

impl<'a> ContractRows<'a> {
    pub(super) fn new(base: &'a WorldState, pool: &MemoryBudget) -> Self {
        Self {
            base,
            patches: BTreeMap::new(),
            nodes: None,
            economy: ContractEconomy::default(),
            observation_count: 0,
            pool: pool.clone(),
        }
    }

    fn qualify<C: FnMut() -> bool>(&self, ctx: &mut ControlPageContext<'_, C>) -> Result<()> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(1, 0)?;
        if !self.pool.same_pool(ctx.memory_budget()) {
            return Err(invalid());
        }
        Ok(())
    }

    pub(super) fn current_reputation<C: FnMut() -> bool>(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<i64> {
        Ok(self.reputation_entry(id, ctx)?.unwrap_or_default())
    }
    pub(super) fn reputation_entry<C: FnMut() -> bool>(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<i64>> {
        if let Some(latest) = self.economy.score(id, ctx)? {
            return Ok(Some(latest));
        }
        let scores = &self.base.reputation_scores;
        pay_lookup(scores.len(), id, ctx)?;
        Ok(scores.get(id).copied())
    }

    pub(super) fn contribute_reputation_delta<C: FnMut() -> bool>(
        &mut self,
        actor: &str,
        delta: i64,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        if delta != 0 {
            let score = self.current_reputation(actor, ctx)?.saturating_add(delta);
            self.economy.contribute_score(actor, score, ctx)?;
        }
        Ok(())
    }

    fn patch<C: FnMut() -> bool>(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&ContractPatch>> {
        pay_lookup(self.patches.len(), id, ctx)?;
        let row = self.patches.get(id);
        if row.is_some_and(|row| {
            !row.fee.uses_budget(ctx.memory_budget())
                || !row._key_fee.uses_budget(ctx.memory_budget())
                || row
                    .value
                    .open_or_accepted
                    .as_ref()
                    .is_some_and(|open| !open.uses_budget(ctx.memory_budget()))
                || row.value.terminal.as_ref()
                    .is_some_and(|terminal| !terminal.row.uses_budget(ctx.memory_budget()))
        }) {
            return Err(invalid());
        }
        Ok(row.map(|row| &row.value))
    }

    fn current<'row, C: FnMut() -> bool>(
        &'row self,
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<ContractView<'row>>> {
        self.qualify(ctx)?;
        let patch = self.patch(id, ctx)?;
        if let Some(terminal) = patch.and_then(|patch| patch.terminal.as_ref()) {
            return Ok(Some(ContractView { terms: &terminal.row, status: terminal.row.status }));
        }
        let terms = if let Some(terms) = patch.and_then(|patch| patch.open_or_accepted.as_deref()) {
            Some(terms)
        } else {
            pay_lookup(self.base.economic_contracts.len(), id, ctx)?;
            self.base.economic_contracts.get(id)
        };
        Ok(terms.map(|terms| ContractView {
            terms,
            status: terms.status,
        }))
    }

    /// Lend already accepted output at its actual position in the caller's
    /// FIFO. The contract stage precedes the per-organization observations.
    pub(super) fn settled_stages<'row, C: FnMut() -> bool>(
        &'row self,
        id: &'row str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<impl Iterator<Item = OrganizationActivityStage<'row>> + use<'row, C>> {
        self.qualify(ctx)?;
        let terminal = self.patch(id, ctx)?.and_then(|patch| patch.terminal.as_ref());
        let contract = terminal.map(|terminal| OrganizationActivityStage::EconomicContract {
            key: id,
            row: &terminal.row,
        });
        Ok(contract.into_iter().chain(
            terminal.and_then(|terminal| terminal.evidence.as_ref())
                .into_iter().flat_map(|evidence| evidence.change().stages()),
        ))
    }

    fn prepare<C: FnMut() -> bool>(
        &self,
        id: &str,
        value: ContractPatch,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedContract> {
        let present = self.patch(id, ctx)?.is_some();
        let count = self
            .patches
            .len()
            .checked_add(usize::from(!present))
            .ok_or_else(invalid)?;
        pay_lookup(count, id, ctx)?;
        let growth = MapGrowth::prepare::<String, Update<ContractPatch>, _>(
            count,
            self.nodes.as_ref(),
            ctx,
        )?;
        let marker = ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?;
        let change = Update::new(id, Admitted::new(value, marker), ctx)?;
        Ok(PreparedContract {
            change,
            growth,
            present,
        })
    }
}

struct PreparedContract {
    change: Update<ContractPatch>,
    growth: MapGrowth,
    present: bool,
}
impl PreparedContract {
    fn apply(self, rows: &mut ContractRows<'_>) {
        let Self {
            mut change,
            growth,
            present,
        } = self;
        if let Some(ordinal) = change
            .value
            .terminal
            .as_ref()
            .and_then(|row| row.observation_ordinal)
        {
            debug_assert_eq!(rows.observation_count, ordinal);
            rows.observation_count = ordinal + 1;
        }
        growth.apply(&mut rows.nodes);
        if present {
            let prior = rows
                .patches
                .get_mut(&change.key)
                .expect("previously read contract");
            if change.value.terminal.is_some() {
                prior.value = change.value;
            } else {
                prior.value.open_or_accepted = change.value.open_or_accepted;
            }
        } else {
            let key = std::mem::take(&mut change.key);
            rows.patches.insert(key, change);
        }
    }
}

struct ContractStage<'a, 'base> {
    stage: &'a TrustedCommandStage<'base>,
    stock_guard: PreparedGuard,
    action_id: ActionId,
    treasury: &'a BTreeMap<ResourceKind, i64>,
    stocks: &'a BTreeMap<String, CommandAgentResourceUpdate>,
}

struct ContractSource<'a, 'base, 'c, 'tx, C> {
    contracts: &'a ContractRows<'base>,
    policy: &'a crate::GameplayPolicyState,
    permissions: &'a super::data_permissions::PermissionRows<'base>,
    actors: &'a AgentRows<'base>,
    stage: Option<ContractStage<'a, 'base>>,
    ctx: &'c mut ControlPageContext<'tx, C>,
}

impl<'a, C: FnMut() -> bool> ContractSource<'a, '_, '_, '_, C> {
    fn stage_stock(&mut self, id: &str) -> Result<Option<&'a CommandAgentResourceUpdate>> {
        let Some(stage) = &self.stage else {
            return Ok(None);
        };
        pay_lookup(stage.stocks.len(), id, self.ctx)?;
        Ok(stage.stocks.get(id))
    }
}

impl<'a, C: FnMut() -> bool> ContractRead<'a> for ContractSource<'a, '_, '_, '_, C> {
    type Error = PagedActionError;
    fn work(&mut self, visits: u64, bytes: usize) -> Result<()> {
        self.ctx
            .charge_work(visits, u64::try_from(bytes).map_err(|_| invalid())?)?;
        Ok(())
    }
    fn agent_exists(&mut self, id: &str) -> Result<bool> {
        self.actors.build_actor_exists(id, self.ctx)
    }
    fn contract(&mut self, id: &str) -> Result<Option<ContractView<'a>>> {
        self.contracts.current(id, self.ctx)
    }
    fn blocked(&mut self, creator: &str, counterparty: &str) -> Result<bool> {
        for id in &self.policy.blocked_agents {
            self.work(2, creator.len().saturating_add(counterparty.len()))?;
            if id == creator || id == counterparty {
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn active_count(&mut self, creator: &str) -> Result<usize> {
        let mut count = 0_usize;
        let retained = &self.contracts.base.economic_contracts;
        for (key, row) in retained {
            self.work(1, creator.len())?;
            if row.creator_agent_id == creator
                && matches!(row.status, EconomicContractStatus::Open | EconomicContractStatus::Accepted)
                && self.contracts.patch(key, self.ctx)?.is_none_or(|patch| patch.terminal.is_none())
            {
                count = count.checked_add(1).ok_or_else(invalid)?;
            }
        }
        for key in self.contracts.patches.keys() {
            self.work(1, creator.len())?;
            if let Some(row) = self.contracts.patch(key, self.ctx)?
                .filter(|patch| patch.terminal.is_none())
                .and_then(|patch| patch.open_or_accepted.as_ref())
                && row.creator_agent_id == creator
            {
                pay_lookup(retained.len(), key, self.ctx)?;
                if !retained.contains_key(key) {
                    count = count.checked_add(1).ok_or_else(invalid)?;
                }
            }
        }
        Ok(count)
    }
    fn quota(&self) -> usize {
        usize::from(
            self.policy.max_open_contracts_per_agent,
        )
    }
    fn pair_last(&mut self, creator: &str, counterparty: &str) -> Result<Option<WorldTime>> {
        let (key, fee) = pair_key(creator, counterparty, self.ctx)?;
        if let Some(latest) = self.contracts.economy.pair_last(&key, self.ctx)? {
            return Ok(Some(latest));
        }
        let values = &self.contracts.base.contract_pair_last_success_settled_at;
        pay_lookup(values.len(), &key, self.ctx)?;
        let last = values.get(&key).copied();
        drop(key);
        drop(fee);
        Ok(last)
    }
    fn data_permitted(&mut self, owner: &str, accessor: &str) -> Result<bool> {
        self.work(1, owner.len())?;
        if owner == accessor {
            return Ok(true);
        }
        self.permissions.granted(owner, accessor, self.ctx)
    }
    fn tax_bps(&self, kind: ResourceKind) -> u16 {
        admission::tax_bps(self.policy, kind)
    }
    fn balance(&mut self, id: &str, kind: ResourceKind) -> Result<Option<i64>> {
        if let Some(stock) = self.stage_stock(id)? {
            self.work(4, 2 * size_of::<(ResourceKind, i64)>())?;
            return Ok(Some(stock.resources.get(kind)));
        }
        self.actors.latest_actor_stock(id, kind, self.ctx)
    }
    fn reward_window(&mut self, id: &str) -> Result<RewardWindow> {
        if let Some(latest) = self.contracts.economy.window(id, self.ctx)? {
            return Ok(latest);
        }
        let state = self.contracts.base;
        pay_lookup(
            state.reputation_reward_window_started_at.len(),
            id,
            self.ctx,
        )?;
        pay_lookup(
            state.reputation_reward_window_accumulated.len(),
            id,
            self.ctx,
        )?;
        Ok(admission::reward_window(state, id))
    }
}
impl<'a, C: FnMut() -> bool> SettlementRead<'a> for ContractSource<'a, '_, '_, '_, C> {
    fn treasury(&mut self, kind: ResourceKind) -> Result<i64> {
        if let Some(treasury) = self.stage.as_ref().map(|stage| stage.treasury) {
            self.work(3, size_of::<i64>())?;
            if let Some(balance) = treasury.get(&kind) {
                return Ok(*balance);
            }
        } else if let Some(latest) = self.contracts.economy.treasury(kind) {
            self.work(1, size_of::<i64>())?;
            return Ok(latest);
        }
        self.work(3, size_of::<i64>())?;
        Ok(self
            .contracts
            .base
            .resources
            .get(&kind)
            .copied()
            .unwrap_or_default())
    }
    fn reputation(&mut self, id: &str) -> Result<i64> {
        self.contracts.current_reputation(id, self.ctx)
    }
}

fn reject_event<C: FnMut() -> bool>(
    action_id: u64,
    denial: Denial<'_>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent> {
    let reason = match denial {
        Denial::MissingAgent(agent_id) => RejectReasonParts::AgentNotFound { agent_id },
        Denial::InvalidAmount(amount) => RejectReasonParts::InvalidAmount { amount },
        Denial::Insufficient {
            agent,
            kind,
            requested,
            available,
        } => {
            return Ok(ctx.construct_tick_domain_event_body(
                DomainEventParts::ActionRejected {
                    action_id,
                    reason: RejectReasonParts::InsufficientResource {
                        agent_id: agent,
                        kind: &kind,
                        requested,
                        available,
                    },
                },
                maximum,
            )?);
        }
        Denial::Rule(Rule::Fixed(note)) => {
            return Ok(ctx.construct_tick_domain_event_body(
                DomainEventParts::ActionRejected {
                    action_id,
                    reason: RejectReasonParts::RuleDenied {
                        notes: TickTextList::Texts(&[note]),
                    },
                },
                maximum,
            )?);
        }
        Denial::Rule(rule) => {
            let (note, fee) =
                paid_diagnostic::prepare(format_args!("{rule}"), 0, maximum, CAPACITY, ctx)?;
            let event = ctx.construct_tick_domain_event_body(
                DomainEventParts::ActionRejected {
                    action_id,
                    reason: RejectReasonParts::RuleDenied {
                        notes: TickTextList::Texts(&[&note]),
                    },
                },
                maximum,
            );
            drop(note);
            drop(fee);
            return Ok(event?);
        }
    };
    Ok(ctx.construct_tick_domain_event_body(
        DomainEventParts::ActionRejected { action_id, reason },
        maximum,
    )?)
}

fn prepare_open<C: FnMut() -> bool>(
    input: OpenContract<'_>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(OwnedTickDomainEvent, ContractPatch)> {
    let event = ctx.construct_tick_domain_event_body(
        DomainEventParts::EconomicContractOpened {
            creator_agent_id: input.creator,
            contract_id: input.id,
            counterparty_agent_id: input.counterparty,
            fulfillment_kind: input.fulfillment,
            settlement_kind: input.kind,
            settlement_amount: input.amount,
            reputation_stake: input.stake,
            expires_at: input.expires_at,
            description: input.description,
        },
        maximum,
    )?;
    let mut bytes = size_of::<EconomicContractState>();
    for text in [
        input.id,
        input.creator,
        input.counterparty,
        input.description,
    ] {
        ctx.charge_work(1, text.len() as u64)?;
        bytes = bytes.checked_add(text.len()).ok_or_else(invalid)?;
    }
    if bytes > maximum {
        return Err(invalid());
    }
    let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    Ok((
        event,
        ContractPatch {
            open_or_accepted: Some(fee.retain(input.state())),
            terminal: None,
        },
    ))
}

struct PreparedContractWrites {
    contract: PreparedContract,
    actor: PreparedBuildActor,
    materials: PreparedBuildMaterials,
}

pub(super) struct DetachedSettlement<'a> {
    pub(super) event: OwnedTickDomainEvent,
    pub(super) writes: Option<SettlementWrites<'a>>,
}

fn settlement_error<C: FnMut() -> bool>(
    error: SettlementError<'_, PagedActionError>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<PagedActionError> {
    let (error, fee) = match error {
        SettlementError::Source(error) => return Ok(error),
        SettlementError::Invalid(reason) => {
            let (reason, fee) = paid_diagnostic::prepare(
                format_args!("{reason}"),
                size_of::<WorldError>(),
                maximum,
                CAPACITY,
                ctx,
            )?;
            (WorldError::ResourceBalanceInvalid { reason }, fee)
        }
        SettlementError::MissingAgent(id) => {
            let (agent_id, fee) = paid_diagnostic::prepare(
                format_args!("{id}"),
                size_of::<WorldError>(),
                maximum,
                CAPACITY,
                ctx,
            )?;
            (WorldError::AgentNotFound { agent_id }, fee)
        }
    };
    Ok(StageError::PaidWorld { error, _fee: fee }.into())
}

pub(super) fn world_binding<C: FnMut() -> bool>(
    world: &crate::world::World,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<ReservedValue<String>>> {
    use oasis7_world_state::util::{JsonHashWorkErrorV1, hash_json_with_work_v1};
    ctx.charge_work(1, 0)?;
    let Some(preimage) = world.world_rule_binding_preimage() else {
        return Ok(None);
    };
    for text in [preimage.0, preimage.1, preimage.2, preimage.3] {
        ctx.charge_work(1, text.len() as u64)?;
    }
    let fee = ctx.memory_budget().reserve(64, MemoryClass::Ordinary)?;
    let _codec_fee = ctx.memory_budget().reserve(1024, MemoryClass::Ordinary)?;
    match hash_json_with_work_v1(&preimage, &mut |visits, bytes| {
        ctx.charge_work(visits, bytes)
    }) {
        Ok(value) => Ok(Some(fee.retain(value))),
        Err(JsonHashWorkErrorV1::Work(error)) => Err(error.into()),
        Err(JsonHashWorkErrorV1::Codec(_error)) => Ok(None),
    }
}

fn settlement_body<C: FnMut() -> bool>(
    input: SettleContract<'_>,
    binding: Option<&str>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent> {
    Ok(ctx.construct_tick_domain_event_body(
        DomainEventParts::EconomicContractSettled {
            operator_agent_id: input.operator,
            contract_id: input.id,
            world_binding: binding,
            success: true,
            transfer_amount: input.transfer,
            tax_amount: input.tax,
            notes: input.notes,
            creator_reputation_delta: input.reward_creator,
            counterparty_reputation_delta: input.reward_counterparty,
        },
        maximum,
    )?)
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(super) fn contribute_contract_open_or_accept(
        &mut self,
        front: &FrontData,
        maximum: usize,
        admit: impl FnOnce(&OwnedTickDomainEvent, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        self.require_original_contract_front(front)?;
        let Some((event, writes)) = self.prepare_contract_admission(&front.original, maximum, admit)? else {
            return Ok(None);
        };
        if let Some(writes) = writes {
            self.install_contract_admission(writes);
        }
        Ok(Some(event))
    }

    fn prepare_contract_admission(
        &self,
        envelope: &ActionEnvelope,
        maximum: usize,
        admit: impl FnOnce(&OwnedTickDomainEvent, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<Option<(OwnedTickDomainEvent, Option<PreparedContractWrites>)>> {
        let now = self.clock.time();
        self.contribute(|ctx| {
            self.contracts.qualify(ctx)?;
            if !matches!(
                &envelope.action,
                Action::OpenEconomicContract { .. } | Action::AcceptEconomicContract { .. }
            ) {
                return Ok(None);
            }
            let mut read = ContractSource {
                contracts: &self.contracts,
                policy: self.latest_gameplay_policy(ctx)?,
                permissions: &self.data_permissions,
                actors: &self.agents,
                stage: None,
                ctx,
            };
            let (event, writes) = match admission::decide(&envelope.action, now, &mut read)? {
                Some(Decision::Open(input)) => {
                    let (event, patch) = prepare_open(input, maximum, read.ctx)?;
                    (event, Some((input.id, input.creator, patch)))
                }
                Some(Decision::Accept { id, accepter }) => {
                    let terms = self.contracts.current(id, read.ctx)?.ok_or_else(invalid)?.terms;
                    let mut bytes = size_of::<EconomicContractState>();
                    for field in [
                        &terms.contract_id,
                        &terms.creator_agent_id,
                        &terms.counterparty_agent_id,
                        &terms.description,
                    ].into_iter().chain(terms.settlement_notes.iter()) {
                        read.ctx.charge_work(1, (field.len() as u64).saturating_mul(2))?;
                        bytes = bytes.checked_add(field.len()).ok_or_else(invalid)?;
                    }
                    if bytes > maximum {
                        return Err(invalid());
                    }
                    let fee = read.ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
                    let mut accepted = terms.clone();
                    accepted.status = EconomicContractStatus::Accepted;
                    accepted.accepted_at = Some(now);
                    let event = read.ctx.construct_tick_domain_event_body(
                        DomainEventParts::EconomicContractAccepted {
                            accepter_agent_id: accepter,
                            contract_id: id,
                        },
                        maximum,
                    )?;
                    (
                        event,
                        Some((
                            id,
                            accepter,
                            ContractPatch {
                                open_or_accepted: Some(fee.retain(accepted)),
                                terminal: None,
                            },
                        )),
                    )
                }
                Some(Decision::Reject(reason)) => (
                    reject_event(envelope.id, reason, maximum, read.ctx)?,
                    None,
                ),
                _ => return Err(invalid()),
            };
            let writes = writes
                .map(|(id, actor, patch)| {
                    Ok::<_, PagedActionError>(PreparedContractWrites {
                        contract: self.contracts.prepare(id, patch, read.ctx)?,
                        actor: self
                            .agents
                            .prepare_build_actor(actor, None, now, read.ctx)?,
                        materials: self.materials.prepare_ledger_writes(
                            &MaterialLedgerId::World,
                            std::iter::empty,
                            false,
                            maximum,
                            read.ctx,
                        )?,
                    })
                })
                .transpose()?;
            Ok(admit(&event, read.ctx)?.then_some((event, writes)))
        })
    }

    fn install_contract_admission(&mut self, writes: PreparedContractWrites) {
        writes.contract.apply(&mut self.contracts);
        writes.actor.apply(&mut self.agents);
        writes.materials.apply(&mut self.materials);
    }

    /// Carry the finished action body and all paid state effects through one
    /// admission. An ordinary action rejection reaches admission with no writes.
    // dark: #8600
    pub(super) fn contribute_contract_settlement(
        &mut self,
        front: &FrontData,
        earlier_organization: &[OrganizationActivityStage<'_>],
        maximum: usize,
        admit: impl FnOnce(&OwnedTickDomainEvent, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        self.require_original_contract_front(front)?;
        let Some((event, writes)) = self.prepare_contract_result(
            &front.original,
            ContractOrganizationSource::Detached(earlier_organization),
            None,
            maximum,
            admit,
        )?
        else {
            return Ok(None);
        };
        if let Some(writes) = writes {
            self.install_contract_settlement(writes, true);
        }
        Ok(Some(event))
    }

    fn prepare_contract_result(
        &self,
        envelope: &ActionEnvelope,
        organization: ContractOrganizationSource<'_>,
        stage: Option<ContractStage<'_, '_>>,
        maximum: usize,
        admit: impl FnOnce(&OwnedTickDomainEvent, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<Option<(OwnedTickDomainEvent, Option<PreparedAtomicWrites>)>> {
        let now = self.clock.time();
        self.contribute(|ctx| {
            let mut read = ContractSource {
                contracts: &self.contracts,
                policy: self.latest_gameplay_policy(ctx)?,
                permissions: &self.data_permissions,
                actors: &self.agents,
                stage,
                ctx,
            };
            let Some(DetachedSettlement { event, writes }) = prepare_native_settlement(envelope, now, maximum, &mut read)? else {
                return Ok(None);
            };
            let prepared = writes
                .as_ref()
                .map(|writes| {
                    prepare_atomic_writes(
                        &mut read,
                        &self.materials,
                        event.value(),
                        (writes, organization),
                        now,
                        maximum,
                    )
                })
                .transpose()?;
            Ok(admit(&event, read.ctx)?.then_some((event, prepared)))
        })
    }

    fn install_contract_settlement(&mut self, writes: PreparedAtomicWrites, detached_treasury: bool) {
        writes.contract.apply(&mut self.contracts);
        writes.economy.apply(&mut self.contracts.economy, detached_treasury);
        for actor in writes.actors.into_iter().flatten() {
            actor.apply(&mut self.agents);
        }
        writes.materials.apply(&mut self.materials);
    }

    // dark: #8600
    pub(super) fn publish_economic_contract<'front>(
        &mut self,
        front: &'front FrontData,
        settled: SettledRuleAction<'front>,
        maximum: usize,
    ) -> Result<Option<(PublishedActionResult, RuleActionOrigin<'front>)>> {
        let envelope = self.admitted_rule_action(front, &settled)?;
        if let Some((event, writes)) =
            self.prepare_contract_admission(envelope, maximum, |_, _| Ok(true))?
        {
            let published =
                self.append_contract_result(front, event, writes.is_some(), None, maximum)?;
            if let Some(writes) = writes {
                self.install_contract_admission(writes);
            }
            return Ok(Some((published, settled.into_origin())));
        }
        if !matches!(&envelope.action, Action::SettleEconomicContract { .. }) {
            return Ok(None);
        }
        self.contribute(|ctx| {
            ctx.charge_work(2, 0)?;
            if self.contracts.treasury_updates().iter().any(Option::is_some) {
                return Err(PagedActionError::Invalid("unordered detached contract treasury"));
            }
            Ok(())
        })?;
        self.ensure_tick_journal_stage()?;
        let stage = self.commands.stage.as_ref().expect("admitted economic contract Stage");
        let fields = stage.indexed_state_root_fields(self.control)?;
        let stock_guard = self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|tx| {
                ctx.contribute(|ctx| {
                    ctx.charge_work(1, size_of::<PreparedGuard>() as u64)?;
                    Ok::<_, PagedActionError>(tx.guard())
                })
            })
        })?;
        let source = ContractStage {
            stage,
            stock_guard,
            action_id: envelope.id,
            stocks: fields.agent_resources,
            treasury: fields.treasury,
        };
        let Some((event, mut writes)) = self.prepare_contract_result(
            envelope,
            ContractOrganizationSource::Current(&self.organization, &self.alliances),
            Some(source),
            maximum,
            |_, _| Ok(true),
        )?
        else {
            return Ok(None);
        };
        let treasury = writes.as_ref().map(|writes| {
            stage.prepare_indexed_contract_treasury(self.control, writes.economy.treasury_update())
        }).transpose()?;
        if let Some(treasury) = &treasury {
            treasury.qualify(stage, self.control)?;
        }
        let stocks = writes
            .as_mut()
            .and_then(|writes| writes.stage_stocks.take());
        let published =
            self.append_contract_result(front, event, writes.is_some(), stocks, maximum)?;
        if let Some(treasury) = treasury {
            treasury.install(self.commands.stage.as_mut().expect("published economic contract Stage"));
        }
        if let Some(writes) = writes {
            self.install_contract_settlement(writes, false);
        }
        Ok(Some((published, settled.into_origin())))
    }

    fn append_contract_result(
        &mut self,
        front: &FrontData,
        body: OwnedTickDomainEvent,
        writes: bool,
        stocks: Option<PreparedNativeActorStocks>,
        maximum: usize,
    ) -> Result<PublishedActionResult> {
        if let Some(accepted) = self.prepare_front_accepted(front, maximum)? {
            self.publish_action_outcome(front, accepted, maximum)?;
        }
        self.ensure_tick_journal_stage()?;
        let index = self.commands.stage.as_ref().expect("admitted economic contract Stage").private_event_count();
        if !writes {
            if stocks.is_some() {
                return self.contribute(|_| Err(invalid()));
            }
            let rejection = self.contribute(|ctx| {
                ctx.charge_work(2, 0)?;
                let DomainEvent::ActionRejected { action_id, reason } = body.value() else {
                    return Err(invalid());
                };
                if *action_id != front.original.id {
                    return Err(invalid());
                }
                Ok(EconomicContractRejection { front, reason })
            })?;
            let outcome = self.prepare_economic_contract_rejected(front, &rejection, maximum)?;
            drop(body);
            let id = self.publish_action_outcome(front, outcome, maximum)?;
            return Ok(PublishedActionResult { id, index });
        }

        let stage = self.commands.stage.as_mut().expect("admitted economic contract Stage");
        let cause = CausedBy::Action(front.original.id);
        let meta = TickEventMeta { caused_by: Some(&cause), ..stage.module_event_metadata() };
        let control = self.control;
        let event = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| ctx.wrap_tick_domain_event(meta, body, maximum).map_err(PagedActionError::from))
        })?;
        let agents = &mut self.agents;
        let id = stage.append_indexed_economic_contract_using(
            control,
            front.original.id,
            event,
            stocks,
            |result| {
                control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| agents.route_mailbox_data(result, maximum, ctx))
                })
            },
        )?;
        Ok(PublishedActionResult { id, index })
    }

    fn require_original_contract_front(&self, front: &FrontData) -> Result<()> {
        self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            if !front.original.uses_budget(ctx.memory_budget()) {
                return Err(invalid());
            }
            Ok(())
        })
    }

    #[cfg(test)]
    pub(super) fn prepare_contract_settlement<'row>(
        &'row self,
        front: &'row FrontData,
        maximum: usize,
    ) -> Result<Option<DetachedSettlement<'row>>> {
        self.require_original_contract_front(front)?;
        self.contribute(|ctx| {
            let mut read = ContractSource {
                contracts: &self.contracts,
                policy: self.latest_gameplay_policy(ctx)?,
                permissions: &self.data_permissions,
                actors: &self.agents,
                stage: None,
                ctx,
            };
            prepare_native_settlement(&front.original, self.clock.time(), maximum, &mut read)
        })
    }
}

fn prepare_native_settlement<'row, C: FnMut() -> bool>(
    envelope: &'row ActionEnvelope,
    now: WorldTime,
    maximum: usize,
    read: &mut ContractSource<'row, '_, '_, '_, C>,
) -> Result<Option<DetachedSettlement<'row>>> {
    read.contracts.qualify(read.ctx)?;
    if !matches!(&envelope.action, Action::SettleEconomicContract { .. }) {
        return Ok(None);
    }
    let input = match admission::decide(&envelope.action, now, read)? {
        Some(Decision::Settle(input)) => input,
        Some(Decision::Reject(reason)) => {
            return Ok(Some(DetachedSettlement {
                event: reject_event(envelope.id, reason, maximum, read.ctx)?,
                writes: None,
            }));
        }
        _ => return Err(invalid()),
    };
    let binding = world_binding(read.actors.projection_base(), read.ctx)?;
    let binding = binding.as_deref().map(String::as_str);
    let event = settlement_body(input, binding, maximum, read.ctx)?;
    let writes = match economic_contract_settlement::prepare_settlement(input, now, read) {
        Ok(writes) => writes,
        Err(error) => return Err(settlement_error(error, maximum, read.ctx)?),
    };
    Ok(Some(DetachedSettlement { event, writes: Some(writes) }))
}

struct PreparedAtomicWrites {
    contract: PreparedContract,
    economy: PreparedEconomy,
    actors: [Option<PreparedBuildActor>; 2],
    stage_stocks: Option<PreparedNativeActorStocks>,
    materials: PreparedBuildMaterials,
}

fn prepare_atomic_writes<C: FnMut() -> bool>(
    read: &mut ContractSource<'_, '_, '_, '_, C>,
    materials: &super::materials::MaterialRows<'_>,
    event: &crate::DomainEvent,
    (writes, organization): (&SettlementWrites<'_>, ContractOrganizationSource<'_>),
    now: WorldTime,
    maximum: usize,
) -> Result<PreparedAtomicWrites> {
    let crate::DomainEvent::EconomicContractSettled {
        contract_id, operator_agent_id, world_binding, success, transfer_amount, tax_amount, notes, ..
    } = event else {
        return Err(invalid());
    };
    let row = read.contracts.current(contract_id, read.ctx)?.ok_or_else(invalid)?;
    let terms = row.terms;
    let mut bytes = size_of::<EconomicContractState>();
    for text in [&terms.contract_id, &terms.creator_agent_id, &terms.counterparty_agent_id, &terms.description, notes] {
        read.ctx.charge_work(1, text.len() as u64)?;
        bytes = bytes.checked_add(text.len()).ok_or_else(invalid)?;
    }
    if bytes > maximum {
        return Err(invalid());
    }
    let fee = read.ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    let settled = fee.retain(EconomicContractState {
        contract_id: terms.contract_id.clone(),
        creator_agent_id: terms.creator_agent_id.clone(),
        counterparty_agent_id: terms.counterparty_agent_id.clone(),
        fulfillment_kind: terms.fulfillment_kind,
        settlement_kind: terms.settlement_kind,
        settlement_amount: terms.settlement_amount,
        reputation_stake: terms.reputation_stake,
        expires_at: terms.expires_at,
        description: terms.description.clone(),
        status: EconomicContractStatus::Settled,
        accepted_at: terms.accepted_at,
        settled_at: Some(now),
        settlement_success: Some(*success),
        transfer_amount: *transfer_amount,
        tax_amount: *tax_amount,
        settlement_notes: Some(notes.clone()),
    });
    let economy = read.contracts.economy.prepare(writes, read.ctx)?;
    let mut actors = [None, None];
    let mut stage_stocks = [None, None];
    for (index, (party, slot)) in [&writes.creator, &writes.counterparty].into_iter().zip(&mut actors).enumerate() {
        if index == 1 && party.id == writes.creator.id {
            continue;
        }
        if let (Some(_), Some(amount)) = (&read.stage, party.balance) {
            let current = read.stage_stock(party.id)?;
            let actor = read.actors.read(party.id, read.ctx)?.ok_or_else(invalid)?;
            let other_kind = match writes.kind {
                ResourceKind::Electricity => ResourceKind::Data,
                ResourceKind::Data => ResourceKind::Electricity,
            };
            let (stock, other_edit) = if let Some(current) = current {
                (&current.resources, None)
            } else {
                let stock = read
                    .actors
                    .resources(party.id, read.ctx)?
                    .ok_or_else(invalid)?;
                let other_edit = read
                    .actors
                    .actor_stock_override(party.id, other_kind, read.ctx)?
                    .map(|value| (other_kind, value));
                (stock, other_edit)
            };
            read.ctx.charge_work(4, size_of::<u64>() as u64)?;
            stage_stocks[index] = Some(NativeActorStock {
                id: party.id,
                stock,
                kind: writes.kind,
                amount,
                other_edit,
                last_active: if party.id == operator_agent_id {
                    now
                } else {
                    actor.last_active_with_stock(current.map(|stock| stock.last_active))
                },
            });
        }
        *slot = Some(read.actors.prepare_actor_stock(
            party.id,
            party.balance.map(|balance| (writes.kind, balance)),
            (party.id == operator_agent_id).then_some(now),
            read.ctx,
        )?);
    }
    let stage_stocks = read
        .stage
        .take()
        .filter(|_| stage_stocks.iter().any(Option::is_some))
        .map(|source| {
            source.stage.prepare_native_actor_stocks(
                ContractActorStockSource {
                    action_id: source.action_id,
                    contract_id,
                    guard: source.stock_guard,
                },
                stage_stocks,
                maximum,
                read.ctx,
            )
        })
        .transpose()?;
    let materials = materials.prepare_ledger_writes(
        &MaterialLedgerId::World,
        std::iter::empty,
        false,
        maximum,
        read.ctx,
    )?;
    let organization_position = match &organization {
        ContractOrganizationSource::Current(rows, _) => rows.input_position(),
        ContractOrganizationSource::Detached(_) => 0,
    };
    let (evidence, prior_organization_edits) = read.observe_settlement(
        organization,
        &settled,
        now,
        world_binding.as_deref(),
        maximum,
    )?;
    let observation_ordinal = if evidence.is_some() {
        let ordinal = read.contracts.observation_count;
        ordinal.checked_add(1).ok_or_else(invalid)?;
        Some(ordinal)
    } else {
        None
    };
    let contract = read.contracts.prepare(
        contract_id,
        ContractPatch {
            open_or_accepted: None,
            terminal: Some(TerminalContract {
                row: settled,
                evidence,
                observation_ordinal,
                organization_position,
                prior_organization_edits,
            }),
        },
        read.ctx,
    )?;
    Ok(PreparedAtomicWrites {
        contract,
        economy,
        actors,
        stage_stocks,
        materials,
    })
}

#[cfg(test)]
#[path = "paged_tick_economic_contract_tests.rs"]
pub(super) mod tests;

#[path = "paged_tick_contract_expiry.rs"]
pub(super) mod expiry;
