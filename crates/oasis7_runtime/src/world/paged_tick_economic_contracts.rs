//! Latest ordinary economic contracts and detached settlement preparation.
use super::super::{Admitted, Update};
use super::{
    FrontData, TickFrame,
    agents::{AgentRows, PreparedBuildActor, pay_lookup},
    build_factory::MapGrowth,
    materials::PreparedBuildMaterials,
};
use crate::world::{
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
    Action, EconomicContractState, EconomicContractStatus, MaterialLedgerId, WorldError,
    WorldState, WorldTime,
};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation, ReservedValue};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, DomainEventParts, OwnedTickDomainEvent, RejectReasonParts, TickTextList,
};
use std::{collections::BTreeMap, mem::size_of};

type Result<T> = std::result::Result<T, PagedActionError>;
const CAPACITY: &str = "tick economic contract capacity or source pool";
fn invalid() -> PagedActionError {
    PagedActionError::Invalid(CAPACITY)
}

#[derive(Default)]
struct ContractPatch {
    opened: Option<ReservedValue<EconomicContractState>>,
    accepted_at: Option<WorldTime>,
}

pub(super) struct ContractRows<'a> {
    base: &'a WorldState,
    patches: BTreeMap<String, Update<ContractPatch>>,
    nodes: Option<MemoryReservation>,
    pool: MemoryBudget,
}

impl<'a> ContractRows<'a> {
    pub(super) fn new(base: &'a WorldState, pool: &MemoryBudget) -> Self {
        Self {
            base,
            patches: BTreeMap::new(),
            nodes: None,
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
                    .opened
                    .as_ref()
                    .is_some_and(|open| !open.uses_budget(ctx.memory_budget()))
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
        let terms = if let Some(terms) = patch.and_then(|patch| patch.opened.as_deref()) {
            Some(terms)
        } else {
            pay_lookup(self.base.economic_contracts.len(), id, ctx)?;
            self.base.economic_contracts.get(id)
        };
        Ok(terms.map(|terms| ContractView {
            terms,
            status: if patch.is_some_and(|patch| patch.accepted_at.is_some()) {
                EconomicContractStatus::Accepted
            } else {
                terms.status
            },
        }))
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
        growth.apply(&mut rows.nodes);
        if present {
            let prior = rows
                .patches
                .get_mut(&change.key)
                .expect("previously read contract");
            prior.value.accepted_at = change.value.accepted_at;
        } else {
            let key = std::mem::take(&mut change.key);
            rows.patches.insert(key, change);
        }
    }
}

struct ContractSource<'a, 'base, 'c, 'tx, C> {
    contracts: &'a ContractRows<'base>,
    actors: &'a AgentRows<'base>,
    ctx: &'c mut ControlPageContext<'tx, C>,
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
        for id in &self.contracts.base.gameplay_policy.blocked_agents {
            self.work(2, creator.len().saturating_add(counterparty.len()))?;
            if id == creator || id == counterparty {
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn active_count(&mut self, creator: &str) -> Result<usize> {
        let mut count = 0_usize;
        for row in self.contracts.base.economic_contracts.values() {
            self.work(1, creator.len())?;
            if row.creator_agent_id == creator
                && matches!(
                    row.status,
                    EconomicContractStatus::Open | EconomicContractStatus::Accepted
                )
            {
                count = count.checked_add(1).ok_or_else(invalid)?;
            }
        }
        // An acceptance does not change the active count. Only new Open rows
        // add to it in this slice. Terminal settlement will join the same view.
        for patch in self.contracts.patches.values() {
            self.work(1, creator.len())?;
            if let Some(row) = &patch.value.opened {
                if !row.uses_budget(self.ctx.memory_budget()) {
                    return Err(invalid());
                }
                if row.creator_agent_id == creator {
                    count = count.checked_add(1).ok_or_else(invalid)?;
                }
            }
        }
        Ok(count)
    }
    fn quota(&self) -> usize {
        usize::from(
            self.contracts
                .base
                .gameplay_policy
                .max_open_contracts_per_agent,
        )
    }
    fn pair_last(&mut self, creator: &str, counterparty: &str) -> Result<Option<WorldTime>> {
        self.work(1, creator.len())?;
        let (first, second) = if creator <= counterparty {
            (creator, counterparty)
        } else {
            (counterparty, creator)
        };
        let (key, fee) = paid_diagnostic::prepare(
            format_args!("{first}|{second}"),
            0,
            usize::MAX,
            CAPACITY,
            self.ctx,
        )?;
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
        let permissions = &self.contracts.base.data_access_permissions;
        pay_lookup(permissions.len(), owner, self.ctx)?;
        let Some(grantees) = permissions.get(owner) else {
            return Ok(false);
        };
        pay_lookup(grantees.len(), accessor, self.ctx)?;
        Ok(grantees.contains(accessor))
    }
    fn tax_bps(&self, kind: ResourceKind) -> u16 {
        admission::tax_bps(self.contracts.base, kind)
    }
    fn balance(&mut self, id: &str, kind: ResourceKind) -> Result<Option<i64>> {
        if kind == ResourceKind::Electricity {
            if !self.actors.build_actor_exists(id, self.ctx)? {
                return Ok(None);
            }
            return self.actors.build_actor_electricity(id, self.ctx).map(Some);
        }
        self.work(3, size_of::<i64>())?;
        Ok(self
            .actors
            .resources(id, self.ctx)?
            .map(|stock| stock.get(kind)))
    }
    fn reward_window(&mut self, id: &str) -> Result<RewardWindow> {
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
        let scores = &self.contracts.base.reputation_scores;
        pay_lookup(scores.len(), id, self.ctx)?;
        Ok(scores.get(id).copied().unwrap_or_default())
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
            opened: Some(fee.retain(input.state())),
            accepted_at: None,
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

fn world_binding<C: FnMut() -> bool>(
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
        let now = self.clock.time();
        let prepared = self.contribute(|ctx| {
            self.contracts.qualify(ctx)?;
            if !front.original.uses_budget(ctx.memory_budget()) {
                return Err(invalid());
            }
            if !matches!(
                &front.original.action,
                Action::OpenEconomicContract { .. } | Action::AcceptEconomicContract { .. }
            ) {
                return Ok(None);
            }
            let mut read = ContractSource {
                contracts: &self.contracts,
                actors: &self.agents,
                ctx,
            };
            let (event, writes) = match admission::decide(&front.original.action, now, &mut read)? {
                Some(Decision::Open(input)) => {
                    let (event, patch) = prepare_open(input, maximum, read.ctx)?;
                    (event, Some((input.id, input.creator, patch)))
                }
                Some(Decision::Accept { id, accepter }) => {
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
                                opened: None,
                                accepted_at: Some(now),
                            },
                        )),
                    )
                }
                Some(Decision::Reject(reason)) => (
                    reject_event(front.original.id, reason, maximum, read.ctx)?,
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
        })?;
        let Some((event, writes)) = prepared else {
            return Ok(None);
        };
        if let Some(writes) = writes {
            writes.contract.apply(&mut self.contracts);
            writes.actor.apply(&mut self.agents);
            writes.materials.apply(&mut self.materials);
        }
        Ok(Some(event))
    }

    /// Prepare all numeric settlement fields on the real FIFO source. The
    /// subsequent evidence reducer and terminal gate own installation.
    pub(super) fn prepare_contract_settlement<'row>(
        &'row self,
        front: &'row FrontData,
        maximum: usize,
    ) -> Result<Option<DetachedSettlement<'row>>> {
        let now = self.clock.time();
        self.contribute(|ctx| {
            self.contracts.qualify(ctx)?;
            if !front.original.uses_budget(ctx.memory_budget()) {
                return Err(invalid());
            }
            if !matches!(
                &front.original.action,
                Action::SettleEconomicContract { .. }
            ) {
                return Ok(None);
            }
            let mut read = ContractSource {
                contracts: &self.contracts,
                actors: &self.agents,
                ctx,
            };
            let input = match admission::decide(&front.original.action, now, &mut read)? {
                Some(Decision::Settle(input)) => input,
                Some(Decision::Reject(reason)) => {
                    return Ok(Some(DetachedSettlement {
                        event: reject_event(front.original.id, reason, maximum, read.ctx)?,
                        writes: None,
                    }));
                }
                _ => return Err(invalid()),
            };
            let binding = world_binding(self.agents.projection_base(), read.ctx)?;
            let binding = binding.as_deref().map(String::as_str);
            let event = settlement_body(input, binding, maximum, read.ctx)?;
            let writes =
                match economic_contract_settlement::prepare_settlement(input, now, &mut read) {
                    Ok(writes) => writes,
                    Err(error) => return Err(settlement_error(error, maximum, read.ctx)?),
                };
            Ok(Some(DetachedSettlement {
                event,
                writes: Some(writes),
            }))
        })
    }
}

#[cfg(test)]
#[path = "paged_tick_economic_contract_tests.rs"]
mod tests;
