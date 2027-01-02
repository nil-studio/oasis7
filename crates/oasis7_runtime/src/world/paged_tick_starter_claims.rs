//! Paid starter claims with latest, same-pool account and supply writes.
use super::super::{Admitted, Update};
use super::{
    FrontData, PublishedActionResult, TickFrame,
    agents::{AgentRows, PreparedBuildActor, pay_lookup},
    build_factory::MapGrowth,
    materials::PreparedBuildMaterials,
    rule_settlement::{RuleActionOrigin, SettledRuleAction},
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
    Action, ActionEnvelope, CausedBy, DomainEvent, MainTokenAccountBalance, MainTokenSupplyState,
    MaterialLedgerId, RejectReason, WorldError, WorldState, WorldTime,
    gameplay_state::StarterOcClaimState,
};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};
use oasis7_world_state::{
    control_page_cbor::{
        ControlPageContext, DomainEventParts, OwnedTickDomainEvent, RejectReasonParts,
        TickEventMeta, TickTextList,
    },
    world::starter_oc_claim_publication::prepare_starter_oc_tokens,
};
use std::{collections::BTreeMap, mem::size_of};

#[path = "paged_tick_claim_token_treasury.rs"]
mod terminal_treasury;
// dark: #8600
#[path = "paged_tick_monetary.rs"]
mod monetary;
#[path = "paged_tick_rewards.rs"]
mod rewards;
use oasis7_world_state::world::node_points_settlement_publication::RewardRows;
// dark: #8600
#[path = "paged_tick_restricted.rs"]
mod restricted;
use oasis7_world_state::state::TickRestrictedRows;
use oasis7_world_state::world::main_token_monetary_publication::MonetaryEdits;
#[path = "paged_tick_claim_token_root.rs"]
mod root;
pub(super) use monetary::PreparedTransferNonce;
use terminal_treasury::OtherTreasuries;
pub(super) use terminal_treasury::PreparedTerminalTokens;

type Result<T> = std::result::Result<T, PagedActionError>;
const CAPACITY: &str = "tick starter claim capacity or source pool";
fn invalid() -> PagedActionError {
    PagedActionError::Invalid(CAPACITY)
}

pub(super) struct ClaimTokenWrite<'a> {
    pub key: &'a str,
    pub account_id: &'a str,
    pub liquid: u128,
    pub vested: u128,
    pub restricted: u128,
    pub fee_grant: u128,
    pub supply: MainTokenSupplyState,
    pub ecosystem: Option<u128>,
    pub liveops: Option<u128>,
}

pub(super) struct StarterRows<'a> {
    base: &'a WorldState,
    rows: BTreeMap<String, Update<StarterOcClaimState>>,
    nodes: Option<MemoryReservation>,
    accounts: BTreeMap<String, Update<Option<MainTokenAccountBalance>>>,
    account_nodes: Option<MemoryReservation>,
    supply: Option<MainTokenSupplyState>,
    ecosystem_treasury: Option<u128>,
    liveops_treasury: Option<u128>,
    other_treasury: OtherTreasuries,
    monetary: MonetaryEdits,
    rewards: RewardRows,
    reward_fee: Option<MemoryReservation>,
    restricted: TickRestrictedRows,
    grant_nodes: Option<MemoryReservation>,
    topup_nodes: Option<MemoryReservation>,
    monetary_fee: Option<MemoryReservation>,
    memory: MemoryBudget,
}

impl<'a> StarterRows<'a> {
    pub(super) fn new(base: &'a WorldState, memory: &MemoryBudget) -> Self {
        Self {
            base,
            rows: BTreeMap::new(),
            monetary: Default::default(),
            rewards: Default::default(),
            reward_fee: None,
            restricted: Default::default(),
            grant_nodes: None,
            topup_nodes: None,
            monetary_fee: None,
            nodes: None,
            accounts: BTreeMap::new(),
            account_nodes: None,
            supply: None,
            ecosystem_treasury: None,
            liveops_treasury: None,
            other_treasury: OtherTreasuries::default(),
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

    fn check_row<T, C: FnMut() -> bool>(
        row: &Update<T>,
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
    ) -> Result<Option<(&str, &StarterOcClaimState)>> {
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
        self.write_at(key, ctx)
    }

    pub(super) fn account<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&MainTokenAccountBalance>> {
        self.qualify(ctx)?;
        pay_lookup(self.accounts.len(), key, ctx)?;
        if let Some(row) = self.accounts.get(key) {
            Self::check_row(row, ctx)?;
            return Ok(row.value.as_ref());
        }
        pay_lookup(self.base.main_token_balances.len(), key, ctx)?;
        Ok(self.base.main_token_balances.get(key))
    }

    pub(super) fn accepted_account_update<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<Option<&MainTokenAccountBalance>>> {
        self.qualify(ctx)?;
        pay_lookup(self.accounts.len(), key, ctx)?;
        let Some(row) = self.accounts.get(key) else {
            return Ok(None);
        };
        Self::check_row(row, ctx)?;
        Ok(Some(row.value.as_ref()))
    }

    pub(super) fn accepted_account<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&MainTokenAccountBalance>> {
        self.accepted_account_update(key, ctx).map(Option::flatten)
    }

    fn has_staged_account_entry<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool> {
        self.qualify(ctx)?;
        pay_lookup(self.accounts.len(), key, ctx)?;
        let Some(row) = self.accounts.get(key) else {
            return Ok(false);
        };
        Self::check_row(row, ctx)?;
        Ok(true)
    }

    pub(super) fn accepted_supply(&self) -> Option<&MainTokenSupplyState> {
        self.supply.as_ref()
    }

    pub(super) fn accepted_treasury(&self, key: &str) -> Option<u128> {
        match key {
            ECOSYSTEM => self.ecosystem_treasury,
            crate::world::claim_acquisition_admission::LIVEOPS => self.liveops_treasury,
            _ => None,
        }
    }

    pub(super) fn starter_stage_count(&self) -> usize {
        self.rows.len()
    }

    pub(super) fn append_starter_stages<'row, C: FnMut() -> bool>(
        &'row self,
        stages: &mut Vec<(&'row str, Option<&'row StarterOcClaimState>)>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        self.qualify(ctx)?;
        if stages.capacity().saturating_sub(stages.len()) < self.rows.len() {
            return Err(invalid());
        }
        for (key, row) in &self.rows {
            Self::check_row(row, ctx)?;
            stages.push((key, Some(&row.value)));
        }
        Ok(())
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
    ) -> Result<u128> {
        if let Some(value) = self.accepted_terminal_treasury(key, ctx)? {
            return Ok(value);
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

    /// Lend the native signed collection decision the count of matching
    /// latest claims and whether its sole match belongs to this collector.
    // dark: #8600 wires this latest binding into native signed collection.
    pub(super) fn collect_data_binding<C: FnMut() -> bool>(
        &self,
        player: &str,
        public_key: &str,
        collector: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(usize, bool)> {
        self.qualify(ctx)?;
        let mut matches = 0_usize;
        let mut last = None;
        let mut record =
            |row: &StarterOcClaimState, ctx: &mut ControlPageContext<'_, C>| -> Result<bool> {
                ctx.charge_work(2, player.len().min(row.player_id.len()) as u64)?;
                if row.player_id != player {
                    return Ok(false);
                }
                let expected = row.public_key.as_deref().unwrap_or_default();
                ctx.charge_work(1, public_key.len().min(expected.len()) as u64)?;
                let matched = row.public_key.as_deref() == Some(public_key);
                matches = matches
                    .checked_add(usize::from(matched))
                    .ok_or_else(invalid)?;
                Ok(matched)
            };
        for (key, row) in &self.base.starter_oc_claims {
            if self.write_at(key, ctx)?.is_none() && record(row, ctx)? {
                last = Some(row.agent_id.as_str());
            }
        }
        for row in self.rows.values() {
            Self::check_row(row, ctx)?;
            if record(&row.value, ctx)? {
                last = Some(row.value.agent_id.as_str());
            }
        }
        let belongs = if let (1, Some(sole)) = (matches, last) {
            ctx.charge_work(1, collector.len().min(sole.len()) as u64)?;
            sole == collector
        } else {
            false
        };
        Ok((matches, belongs))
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
            if select(&row.value) == Some(value) {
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
        let account_key = input.account_id();
        let account = self.account(account_key, ctx)?;
        if let Some(account) = account {
            ctx.charge_work(1, account.account_id.len() as u64)?;
        }
        let token = match prepare_starter_oc_tokens(
            account_key,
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
        let mut bytes = size_of::<StarterOcClaimState>();
        for text in [
            Some(input.agent),
            Some(input.player),
            Some(input.key()),
            input.source,
        ]
        .into_iter()
        .flatten()
        {
            ctx.charge_work(1, text.len() as u64)?;
            bytes = bytes.checked_add(text.len()).ok_or_else(invalid)?;
        }
        let token_maximum = maximum.checked_sub(bytes).ok_or_else(invalid)?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let tokens = self.prepare_token_write(
            ClaimTokenWrite {
                key: account_key,
                account_id: account_key,
                liquid: token.liquid,
                vested: account.map_or(0, |row| row.vested_balance),
                restricted: account.map_or(0, |row| row.restricted_starter_claim_balance),
                fee_grant: account.map_or(0, |row| row.restricted_fee_grant_balance),
                supply: token.supply,
                ecosystem: token.treasury,
                liveops: None,
            },
            token_maximum,
            ctx,
        )?;
        let row = StarterOcClaimState {
            agent_id: input.agent.into(),
            player_id: input.player.into(),
            public_key: Some(input.key().to_owned()),
            amount: STARTER_OC_CLAIM_AMOUNT,
            claimed_at: now,
            source_treasury_bucket_id: input.source.map(str::to_owned),
        };
        let count = self.rows.len().checked_add(1).ok_or_else(invalid)?;
        pay_lookup(count, input.agent, ctx)?;
        let growth = MapGrowth::prepare::<String, Update<StarterOcClaimState>, _>(
            count,
            self.nodes.as_ref(),
            ctx,
        )?;
        let row = Update::new(input.agent, Admitted::new(row, fee), ctx)?;
        Ok(PreparedStarter {
            row,
            growth,
            tokens,
        })
    }

    pub(super) fn prepare_token_write<C: FnMut() -> bool>(
        &self,
        write: ClaimTokenWrite<'_>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedTokens> {
        let present = self.has_staged_account_entry(write.key, ctx)?;
        let count = self
            .accounts
            .len()
            .checked_add(usize::from(!present))
            .ok_or_else(invalid)?;
        pay_lookup(count, write.key, ctx)?;
        let growth = MapGrowth::prepare::<String, Update<Option<MainTokenAccountBalance>>, _>(
            count,
            self.account_nodes.as_ref(),
            ctx,
        )?;
        ctx.charge_work(1, write.account_id.len() as u64)?;
        let bytes = size_of::<Option<MainTokenAccountBalance>>()
            .checked_add(write.account_id.len())
            .filter(|bytes| *bytes <= maximum)
            .ok_or_else(invalid)?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let row = Some(MainTokenAccountBalance {
            account_id: write.account_id.into(),
            liquid_balance: write.liquid,
            vested_balance: write.vested,
            restricted_starter_claim_balance: write.restricted,
            restricted_fee_grant_balance: write.fee_grant,
        });
        let account = Update::new(write.key, Admitted::new(row, fee), ctx)?;
        Ok(PreparedTokens {
            account,
            growth,
            supply: write.supply,
            ecosystem: write.ecosystem,
            liveops: write.liveops,
        })
    }

    pub(super) fn install_token_prune<C: FnMut() -> bool>(
        &mut self,
        key: &str,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        let present = self.has_staged_account_entry(key, ctx)?;
        let count = self
            .accounts
            .len()
            .checked_add(usize::from(!present))
            .ok_or_else(invalid)?;
        pay_lookup(count, key, ctx)?;
        let growth = MapGrowth::prepare::<String, Update<Option<MainTokenAccountBalance>>, _>(
            count,
            self.account_nodes.as_ref(),
            ctx,
        )?;
        let bytes = size_of::<Option<MainTokenAccountBalance>>();
        if bytes > maximum {
            return Err(invalid());
        }
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let mut account = Update::new(key, Admitted::new(None, fee), ctx)?;
        growth.apply(&mut self.account_nodes);
        self.accounts
            .insert(std::mem::take(&mut account.key), account);
        Ok(())
    }
}

pub(super) struct PreparedTokens {
    account: Update<Option<MainTokenAccountBalance>>,
    growth: MapGrowth,
    supply: MainTokenSupplyState,
    ecosystem: Option<u128>,
    liveops: Option<u128>,
}

impl PreparedTokens {
    /// Loan the funded detached upkeep result to its actual terminal followup.
    pub(super) fn projected(
        &self,
    ) -> (
        &MainTokenAccountBalance,
        &MainTokenSupplyState,
        Option<u128>,
    ) {
        (
            self.account.value.as_ref().expect("funded token write"),
            &self.supply,
            self.ecosystem,
        )
    }

    pub(super) fn apply(self, rows: &mut StarterRows<'_>) {
        let Self {
            mut account,
            growth,
            supply,
            ecosystem,
            liveops,
        } = self;
        growth.apply(&mut rows.account_nodes);
        rows.accounts
            .insert(std::mem::take(&mut account.key), account);
        rows.supply = Some(supply);
        if let Some(treasury) = ecosystem {
            rows.ecosystem_treasury = Some(treasury);
        }
        if let Some(treasury) = liveops {
            rows.liveops_treasury = Some(treasury);
        }
    }
}

struct PreparedStarter {
    row: Update<StarterOcClaimState>,
    growth: MapGrowth,
    tokens: PreparedTokens,
}

impl PreparedStarter {
    fn apply(self, rows: &mut StarterRows<'_>) {
        let Self {
            mut row,
            growth,
            tokens,
        } = self;
        growth.apply(&mut rows.nodes);
        let prior = rows.rows.insert(std::mem::take(&mut row.key), row);
        debug_assert!(prior.is_none());
        tokens.apply(rows);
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
    fn liquid(&mut self, id: &str) -> Result<u128> {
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
        self.rows.qualify(self.ctx)?;
        self.ctx.charge_work(
            (self
                .rows
                .rows
                .len()
                .saturating_add(self.rows.base.starter_oc_claims.len())
                .saturating_mul(2)) as u64,
            0,
        )?;
        for row in self.rows.rows.values() {
            StarterRows::check_row(row, self.ctx)?;
            self.ctx.charge_work(1, key.len() as u64)?;
            if row
                .value
                .public_key
                .as_deref()
                .is_some_and(|pk| pk.eq_ignore_ascii_case(key))
            {
                return Ok(true);
            }
        }
        for claim in self.rows.base.starter_oc_claims.values() {
            self.ctx.charge_work(1, key.len() as u64)?;
            if claim
                .public_key
                .as_deref()
                .is_some_and(|pk| pk.eq_ignore_ascii_case(key))
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn treasury(&mut self) -> Result<u128> {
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

pub(super) struct StarterClaimRejection<'a> {
    front: &'a FrontData,
    reason: &'a RejectReason,
}

impl<'a> StarterClaimRejection<'a> {
    pub(super) fn reason_for(&self, front: &FrontData) -> Option<&'a RejectReason> {
        std::ptr::eq(front, self.front).then_some(self.reason)
    }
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
        self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            if !front.original.uses_budget(ctx.memory_budget()) {
                return Err(invalid());
            }
            Ok(())
        })?;
        let Some((event, changes)) = self.prepare_starter_claim(&front.original, maximum, admit)?
        else {
            return Ok(None);
        };
        if let Some(changes) = changes {
            self.install_starter_claim(changes);
        }
        Ok(Some(event))
    }

    fn prepare_starter_claim(
        &self,
        envelope: &ActionEnvelope,
        maximum: usize,
        admit: impl FnOnce(&OwnedTickDomainEvent, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<Option<(OwnedTickDomainEvent, Option<StarterWrites>)>> {
        let now = self.clock.time();
        self.contribute(|ctx| {
            self.starter_claims.qualify(ctx)?;
            let Action::ClaimStarterOc {
                agent_id,
                player_id,
                public_key,
                ..
            } = &envelope.action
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
                                public_key: Some(input.key()),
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
                    Err(denial) => (reject(envelope.id, denial, maximum, read.ctx)?, None),
                };
            Ok(admit(&event, read.ctx)?.then_some((event, changes)))
        })
    }

    fn install_starter_claim(&mut self, changes: StarterWrites) {
        changes.starter.apply(&mut self.starter_claims);
        changes.actor.apply(&mut self.agents);
        changes.materials.apply(&mut self.materials);
    }

    // dark: #8600
    pub(super) fn publish_starter_claim<'front>(
        &mut self,
        front: &'front FrontData,
        settled: SettledRuleAction<'front>,
        maximum: usize,
    ) -> Result<Option<(PublishedActionResult, RuleActionOrigin<'front>)>> {
        let selected = self.admitted_rule_action(front, &settled)?;
        let Some((body, changes)) =
            self.prepare_starter_claim(selected, maximum, |_, _| Ok(true))?
        else {
            return Ok(None);
        };
        if let Some(accepted) = self.prepare_front_accepted(front, maximum)? {
            self.publish_action_outcome(front, accepted, maximum)?;
        }
        self.ensure_tick_journal_stage()?;
        let stage = self
            .commands
            .stage
            .as_ref()
            .expect("admitted starter Claim Stage");
        let index = self.contribute(|ctx| {
            ctx.charge_work(1, size_of::<usize>() as u64)?;
            Ok(stage.private_event_count())
        })?;
        let Some(changes) = changes else {
            let rejection = self.contribute(|ctx| {
                ctx.charge_work(2, size_of::<u64>() as u64)?;
                match body.value() {
                    DomainEvent::ActionRejected { action_id, reason }
                        if *action_id == front.original.id =>
                    {
                        Ok(StarterClaimRejection { front, reason })
                    }
                    _ => Err(invalid()),
                }
            })?;
            let outcome = self.prepare_starter_claim_rejected(front, &rejection, maximum)?;
            drop(body);
            let id = self.publish_action_outcome(front, outcome, maximum)?;
            return Ok(Some((
                PublishedActionResult { id, index },
                settled.into_origin(),
            )));
        };
        let cause = CausedBy::Action(front.original.id);
        let meta = TickEventMeta {
            caused_by: Some(&cause),
            ..stage.module_event_metadata()
        };
        let event = self.contribute(|ctx| {
            ctx.wrap_tick_domain_event(meta, body, maximum)
                .map_err(PagedActionError::from)
        })?;
        let stage = self
            .commands
            .stage
            .as_mut()
            .expect("admitted starter Claim Stage");
        let agents = &mut self.agents;
        let control = self.control;
        let id = stage.append_indexed_starter_claim_using(
            control,
            front.original.id,
            event,
            |body| {
                control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| agents.route_mailbox_data(body, maximum, ctx))
                })
            },
        )?;
        self.install_starter_claim(changes);
        Ok(Some((
            PublishedActionResult { id, index },
            settled.into_origin(),
        )))
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_tick_starter_claim_tests.rs"]
mod tests;
