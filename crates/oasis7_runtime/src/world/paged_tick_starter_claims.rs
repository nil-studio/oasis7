//! Paid starter claims with latest, same-pool account and supply writes.
use super::super::{Admitted, Update};
use super::{
    FrontData, TickFrame,
    agents::{AgentRows, PreparedBuildActor, pay_lookup},
    build_factory::MapGrowth,
    materials::PreparedBuildMaterials,
};
use crate::world::{
    effect_event_stage::StageError,
    paged_actions::PagedActionError,
    paid_diagnostic,
    starter_claim_admission::{
        Denial, ECOSYSTEM, STARTER_OC_CLAIM_AMOUNT, StarterInput, StarterRead, decide_starter,
        startup_supply,
    },
};
use crate::{
    Action, MainTokenAccountBalance, MainTokenSupplyState, MaterialLedgerId, WorldError,
    WorldState, WorldTime, gameplay_state::StarterOcClaimState,
};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};
use oasis7_world_state::{
    control_page_cbor::{
        ControlPageContext, DomainEventParts, OwnedTickDomainEvent, RejectReasonParts, TickTextList,
    },
    world::starter_oc_claim_publication::prepare_starter_oc_tokens,
};
use std::{collections::BTreeMap, mem::size_of};

type Result<T> = std::result::Result<T, PagedActionError>;
const CAPACITY: &str = "tick starter claim capacity or source pool";
fn invalid() -> PagedActionError {
    PagedActionError::Invalid(CAPACITY)
}

struct StarterWrite {
    claim: StarterOcClaimState,
    account: MainTokenAccountBalance,
}

pub(super) struct StarterRows<'a> {
    base: &'a WorldState,
    rows: BTreeMap<String, Update<StarterWrite>>,
    nodes: Option<MemoryReservation>,
    supply: Option<MainTokenSupplyState>,
    ecosystem_treasury: Option<u64>,
    memory: MemoryBudget,
}

impl<'a> StarterRows<'a> {
    pub(super) fn new(base: &'a WorldState, memory: &MemoryBudget) -> Self {
        Self {
            base,
            rows: BTreeMap::new(),
            nodes: None,
            supply: None,
            ecosystem_treasury: None,
            memory: memory.clone(),
        }
    }

    fn qualify<C: FnMut() -> bool>(&self, ctx: &mut ControlPageContext<'_, C>) -> Result<()> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(1, 0)?;
        if !self.memory.same_pool(ctx.memory_budget()) {
            return Err(invalid());
        }
        Ok(())
    }

    fn check_row<C: FnMut() -> bool>(
        row: &Update<StarterWrite>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        ctx.charge_work(1, 0)?;
        if !row.fee.uses_budget(ctx.memory_budget())
            || !row._key_fee.uses_budget(ctx.memory_budget())
        {
            return Err(invalid());
        }
        Ok(())
    }

    fn write_at<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<(&str, &StarterWrite)>> {
        self.qualify(ctx)?;
        pay_lookup(self.rows.len(), key, ctx)?;
        let Some((key, row)) = self.rows.get_key_value(key) else {
            return Ok(None);
        };
        Self::check_row(row, ctx)?;
        Ok(Some((key, &row.value)))
    }

    /// A raw same-pool starter claim to append at the accepting FIFO position.
    // dark: #8600
    pub(super) fn accepted_raw<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<(&str, &StarterOcClaimState)>> {
        Ok(self.write_at(key, ctx)?.map(|(key, row)| (key, &row.claim)))
    }

    pub(super) fn account<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&MainTokenAccountBalance>> {
        if let Some((_, row)) = self.write_at(key, ctx)? {
            return Ok(Some(&row.account));
        }
        pay_lookup(self.base.main_token_balances.len(), key, ctx)?;
        Ok(self.base.main_token_balances.get(key))
    }

    pub(super) fn supply<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<&MainTokenSupplyState> {
        self.qualify(ctx)?;
        Ok(self.supply.as_ref().unwrap_or(&self.base.main_token_supply))
    }

    pub(super) fn treasury<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<u64> {
        self.qualify(ctx)?;
        ctx.charge_work(1, key.len() as u64)?;
        if key == ECOSYSTEM
            && let Some(absolute) = self.ecosystem_treasury
        {
            return Ok(absolute);
        }
        pay_lookup(self.base.main_token_treasury_balances.len(), key, ctx)?;
        Ok(self
            .base
            .main_token_treasury_balances
            .get(key)
            .copied()
            .unwrap_or_default())
    }

    fn claim_exists<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool> {
        if self.accepted_raw(key, ctx)?.is_some() {
            return Ok(true);
        }
        pay_lookup(self.base.starter_oc_claims.len(), key, ctx)?;
        Ok(self.base.starter_oc_claims.contains_key(key))
    }

    fn claimed_value<C: FnMut() -> bool>(
        &self,
        value: &str,
        select: impl Fn(&StarterOcClaimState) -> Option<&str>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool> {
        self.qualify(ctx)?;
        // A successful starter claim never overwrites a committed claim key.
        // Both traversals are over actual retained or newly accepted rows.
        ctx.charge_work(
            (self
                .rows
                .len()
                .saturating_add(self.base.starter_oc_claims.len())
                .saturating_mul(2)) as u64,
            0,
        )?;
        for row in self.rows.values() {
            Self::check_row(row, ctx)?;
            ctx.charge_work(1, value.len() as u64)?;
            if select(&row.value.claim) == Some(value) {
                return Ok(true);
            }
        }
        for claim in self.base.starter_oc_claims.values() {
            ctx.charge_work(1, value.len() as u64)?;
            if select(claim) == Some(value) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn prepare<C: FnMut() -> bool>(
        &self,
        input: &StarterInput<'_>,
        now: WorldTime,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedStarter> {
        let source = input
            .source
            .map(|key| self.treasury(key, ctx).map(|value| (key, value)))
            .transpose()?;
        let supply = self.supply(ctx)?;
        let account = self.account(input.agent, ctx)?;
        if let Some(account) = account {
            ctx.charge_work(1, account.account_id.len() as u64)?;
        }
        let token = match prepare_starter_oc_tokens(
            input.agent,
            STARTER_OC_CLAIM_AMOUNT,
            source,
            supply,
            account,
        ) {
            Ok(token) => token,
            Err(reason) => {
                let (reason, fee) = paid_diagnostic::prepare(
                    format_args!("{reason}"),
                    size_of::<WorldError>(),
                    maximum,
                    CAPACITY,
                    ctx,
                )?;
                return Err(StageError::PaidWorld {
                    error: WorldError::ResourceBalanceInvalid { reason },
                    _fee: fee,
                }
                .into());
            }
        };
        let mut bytes = size_of::<StarterWrite>();
        for text in [
            Some(input.agent),
            Some(input.agent),
            Some(input.player),
            input.key,
            input.source,
        ]
        .into_iter()
        .flatten()
        {
            ctx.charge_work(1, text.len() as u64)?;
            bytes = bytes.checked_add(text.len()).ok_or_else(invalid)?;
        }
        if bytes > maximum {
            return Err(invalid());
        }
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let row = StarterWrite {
            claim: StarterOcClaimState {
                agent_id: input.agent.into(),
                player_id: input.player.into(),
                public_key: input.key.map(str::to_owned),
                amount: STARTER_OC_CLAIM_AMOUNT,
                claimed_at: now,
                source_treasury_bucket_id: input.source.map(str::to_owned),
            },
            account: MainTokenAccountBalance {
                account_id: input.agent.into(),
                liquid_balance: token.liquid,
                vested_balance: account.map_or(0, |row| row.vested_balance),
                restricted_starter_claim_balance: account
                    .map_or(0, |row| row.restricted_starter_claim_balance),
            },
        };
        let count = self.rows.len().checked_add(1).ok_or_else(invalid)?;
        pay_lookup(count, input.agent, ctx)?;
        let growth =
            MapGrowth::prepare::<String, Update<StarterWrite>, _>(count, self.nodes.as_ref(), ctx)?;
        let row = Update::new(input.agent, Admitted::new(row, fee), ctx)?;
        Ok(PreparedStarter {
            row,
            growth,
            supply: token.supply,
            treasury: token.treasury,
        })
    }
}

struct PreparedStarter {
    row: Update<StarterWrite>,
    growth: MapGrowth,
    supply: MainTokenSupplyState,
    treasury: Option<u64>,
}

impl PreparedStarter {
    fn apply(self, rows: &mut StarterRows<'_>) {
        let Self {
            mut row,
            growth,
            supply,
            treasury,
        } = self;
        growth.apply(&mut rows.nodes);
        let prior = rows.rows.insert(std::mem::take(&mut row.key), row);
        debug_assert!(prior.is_none());
        rows.supply = Some(supply);
        if let Some(treasury) = treasury {
            rows.ecosystem_treasury = Some(treasury);
        }
    }
}

struct StarterSource<'view, 'source, 'io, 'ctx, C> {
    rows: &'view StarterRows<'source>,
    actors: &'view AgentRows<'source>,
    ctx: &'io mut ControlPageContext<'ctx, C>,
}

impl<C: FnMut() -> bool> StarterRead for StarterSource<'_, '_, '_, '_, C> {
    type Error = PagedActionError;

    fn work(&mut self, bytes: usize) -> Result<()> {
        self.ctx.charge_work(1, bytes as u64)?;
        Ok(())
    }
    fn actor_exists(&mut self, id: &str) -> Result<bool> {
        self.actors.build_actor_exists(id, self.ctx)
    }
    fn reserved_supplier(&mut self, id: &str) -> Result<bool> {
        self.rows
            .base
            .is_ordinary_starter_supplier_with(id, &mut |visits, bytes| {
                self.ctx.charge_work(visits, bytes).map_err(Into::into)
            })
    }
    fn manufactured(&mut self, id: &str) -> Result<bool> {
        self.rows
            .base
            .is_manufactured_agent_with(id, &mut |visits, bytes| {
                self.ctx.charge_work(visits, bytes).map_err(Into::into)
            })
    }
    fn liquid(&mut self, id: &str) -> Result<u64> {
        Ok(self
            .rows
            .account(id, self.ctx)?
            .map_or(0, |row| row.liquid_balance))
    }
    fn claimed_agent(&mut self, id: &str) -> Result<bool> {
        self.rows.claim_exists(id, self.ctx)
    }
    fn claimed_player(&mut self, id: &str) -> Result<bool> {
        self.rows
            .claimed_value(id, |row| Some(row.player_id.as_str()), self.ctx)
    }
    fn claimed_key(&mut self, key: &str) -> Result<bool> {
        self.rows
            .claimed_value(key, |row| row.public_key.as_deref(), self.ctx)
    }
    fn treasury(&mut self) -> Result<u64> {
        self.rows.treasury(ECOSYSTEM, self.ctx)
    }
    fn startup_supply(&mut self) -> Result<bool> {
        Ok(startup_supply(self.rows.supply(self.ctx)?))
    }
}

struct StarterWrites {
    starter: PreparedStarter,
    actor: PreparedBuildActor,
    materials: PreparedBuildMaterials,
}

fn reject<C: FnMut() -> bool>(
    action_id: u64,
    denial: Denial<'_>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent> {
    if let Denial::MissingAgent(agent_id) = denial {
        return Ok(ctx.construct_tick_domain_event_body(
            DomainEventParts::ActionRejected {
                action_id,
                reason: RejectReasonParts::AgentNotFound { agent_id },
            },
            maximum,
        )?);
    }
    let (note, _fee) =
        paid_diagnostic::prepare(format_args!("{denial}"), 0, maximum, CAPACITY, ctx)?;
    Ok(ctx.construct_tick_domain_event_body(
        DomainEventParts::ActionRejected {
            action_id,
            reason: RejectReasonParts::RuleDenied {
                notes: TickTextList::Texts(&[&note]),
            },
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
    // dark: #8600
    pub(super) fn contribute_starter_claim(
        &mut self,
        front: &FrontData,
        maximum: usize,
        admit: impl FnOnce(&OwnedTickDomainEvent, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        let now = self.clock.time();
        let prepared = self.contribute(|ctx| {
            self.starter_claims.qualify(ctx)?;
            if !front.original.uses_budget(ctx.memory_budget()) {
                return Err(invalid());
            }
            let Action::ClaimStarterOc {
                agent_id,
                player_id,
                public_key,
            } = &front.original.action
            else {
                return Ok(None);
            };
            let mut read = StarterSource {
                rows: &self.starter_claims,
                actors: &self.agents,
                ctx,
            };
            let (event, changes) =
                match decide_starter(agent_id, player_id, public_key.as_deref(), &mut read)? {
                    Ok(input) => {
                        let event = read.ctx.construct_tick_domain_event_body(
                            DomainEventParts::StarterOcClaimed {
                                agent_id: input.agent,
                                player_id: input.player,
                                public_key: input.key,
                                amount: STARTER_OC_CLAIM_AMOUNT,
                                claimed_at: now,
                                source_treasury_bucket_id: input.source,
                            },
                            maximum,
                        )?;
                        let changes = StarterWrites {
                            starter: read.rows.prepare(&input, now, maximum, read.ctx)?,
                            actor: read.actors.prepare_build_actor(
                                input.agent,
                                None,
                                now,
                                read.ctx,
                            )?,
                            materials: self.materials.prepare_ledger_writes(
                                &MaterialLedgerId::World,
                                std::iter::empty,
                                false,
                                maximum,
                                read.ctx,
                            )?,
                        };
                        (event, Some(changes))
                    }
                    Err(denial) => (reject(front.original.id, denial, maximum, read.ctx)?, None),
                };
            Ok(admit(&event, read.ctx)?.then_some((event, changes)))
        })?;
        let Some((event, changes)) = prepared else {
            return Ok(None);
        };
        if let Some(changes) = changes {
            changes.starter.apply(&mut self.starter_claims);
            changes.actor.apply(&mut self.agents);
            changes.materials.apply(&mut self.materials);
        }
        Ok(Some(event))
    }
}

#[cfg(test)]
#[path = "paged_tick_starter_claim_tests.rs"]
mod tests;
