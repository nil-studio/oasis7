//! Real native ClaimAgent event preparation ahead of atomic monetary replay.
use super::{
    FrontData, PublishedActionResult, TickFrame,
    agents::{AgentRows, PreparedBuildActor, pay_lookup},
    claims::{ClaimRows, PreparedAcquiredClaim},
    materials::{MaterialRows, PreparedBuildMaterials},
    rule_settlement::{RuleActionOrigin, SettledRuleAction},
    starter_claims::{ClaimTokenWrite, PreparedTokens, PreparedTransferNonce, StarterRows},
};
use crate::world::{
    claim_acquisition_admission::{
        AcquisitionRead, CanonicalOwnerAccountBuf, ClaimAcquisition, ClaimFunding, Denial, LIVEOPS,
        decide_acquisition, verify_inline_claim_or_release_auth,
    },
    paged_actions::PagedActionError,
    paid_diagnostic,
};
use crate::{
    Action, AgentClaimControlSourceV1, AgentClaimState, CausedBy, DomainEvent,
    MainTokenAccountBalance, MainTokenSupplyState, MaterialLedgerId, RejectReason,
    RestrictedStarterClaimGrantState, RestrictedStarterClaimGrantStatus, WorldState, WorldTime,
    gameplay_state::StarterOcClaimState,
};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_world_state::{
    control_page_cbor::{
        ControlPageContext, ControlPageError, DomainEventParts, OwnedTickDomainEvent,
        RejectReasonParts, TickEventMeta, TickTextList,
    },
    util::{JsonHashWorkErrorV1, hash_json_with_work_v1},
    world::{
        agent_claim_economic_publication::{
            acquisition_control_root, acquisition_digest_preimage, materialize_acquired_agent_claim,
        },
        agent_claim_monetary_replay::{ClaimMonetaryRead, prepare_agent_claim_monetary_replay},
    },
    world_rules::industrial_claim_read::{
        ClaimAcquisitionMeter, ClaimAcquisitionRead, ClaimAcquisitionStages, ClaimOccupancy,
    },
};
use std::{collections::BTreeMap, mem::size_of};

type Result<T> = std::result::Result<T, PagedActionError>;
const CAPACITY: &str = "tick industrial claim capacity or source pool";
type Staged<'a, T> = &'a [(&'a str, Option<&'a T>)];

/// Qualified earlier effect loans, in application order at their outer keys.
#[derive(Clone, Copy, Default)]
pub(super) struct AcquisitionStages<'a> {
    pub(super) claims: ClaimAcquisitionStages<'a>,
    pub(super) accounts: Staged<'a, MainTokenAccountBalance>,
    pub(super) grants: Staged<'a, RestrictedStarterClaimGrantState>,
    pub(super) liveops_balance: Option<u128>,
    pub(super) ecosystem_balance: Option<u128>,
    pub(super) supply: Option<&'a MainTokenSupplyState>,
    pub(super) sequences: Staged<'a, u64>,
    pub(super) last_claim_epoch: Option<u64>,
}

fn latest<'row, V, C: FnMut() -> bool>(
    base: &'row BTreeMap<String, V>,
    staged: Staged<'row, V>,
    key: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<&'row V>> {
    for &(candidate, row) in staged.iter().rev() {
        ctx.charge_work(1, key.len().saturating_add(candidate.len()) as u64)?;
        if candidate == key {
            return Ok(row);
        }
    }
    pay_lookup(base.len(), key, ctx)?;
    Ok(base.get(key))
}

struct PaidAcquisition<'view, 'rows, 'io, 'ctx, C> {
    actors: &'view AgentRows<'rows>,
    contracts: &'view super::economic_contracts::ContractRows<'rows>,
    state: &'view WorldState,
    eval_tick: WorldTime,
    tokens: &'view StarterRows<'rows>,
    staged: AcquisitionStages<'view>,
    ctx: &'io mut ControlPageContext<'ctx, C>,
}

impl<C: FnMut() -> bool> PaidAcquisition<'_, '_, '_, '_, C> {
    fn read<T>(
        &mut self,
        observe: impl FnOnce(
            ClaimAcquisitionRead<'_>,
            &mut ClaimAcquisitionMeter<'_>,
        ) -> std::result::Result<T, ControlPageError>,
    ) -> Result<T> {
        let memory = self.ctx.memory_budget().clone();
        let mut charge = |visits, bytes| self.ctx.charge_work(visits, bytes);
        Ok(observe(
            ClaimAcquisitionRead::new(self.state, self.staged.claims),
            &mut ClaimAcquisitionMeter::new(&mut charge, Some(&memory)),
        )?)
    }
}

impl<C: FnMut() -> bool> AcquisitionRead for PaidAcquisition<'_, '_, '_, '_, C> {
    type Error = PagedActionError;

    fn actor_exists(&mut self, id: &str) -> Result<bool> {
        self.actors.build_actor_exists(id, self.ctx)
    }
    fn reserved_supplier(&mut self, id: &str) -> Result<bool> {
        self.read(|view, meter| view.reserved_supplier(id, meter))
    }
    fn has_claim(&mut self, id: &str) -> Result<bool> {
        self.read(|view, meter| Ok(view.claim(id, meter)?.is_some()))
    }
    fn manufactured(&mut self, id: &str) -> Result<bool> {
        self.read(|view, meter| view.manufactured(id, meter))
    }
    fn bound(&mut self, id: &str) -> Result<bool> {
        self.read(|view, meter| Ok(view.starter(id, meter)?.is_some()))
    }
    fn bound_owner_account(
        &mut self,
        id: &str,
    ) -> Result<std::result::Result<Option<CanonicalOwnerAccountBuf>, &'static str>> {
        self.read(|view, meter| {
            let Some(starter) = view.starter(id, meter)? else {
                return Ok(Ok(None));
            };
            let Some(pk) = starter.public_key.as_deref() else {
                return Ok(Ok(None));
            };
            Ok(CanonicalOwnerAccountBuf::from_public_key(pk).map(Some))
        })
    }
    fn owned(&mut self, id: &str) -> Result<usize> {
        self.read(|view, meter| view.owned_claim_count(id, meter))
    }
    fn occupancy(
        &mut self,
        claimer: &str,
        target: &str,
    ) -> Result<std::result::Result<ClaimOccupancy, &'static str>> {
        self.read(|view, meter| view.bound_occupancy(claimer, target, meter))
    }
    fn reputation(&mut self, id: &str) -> Result<i64> {
        let key = oasis7_world_state::merit_reputation_tracks::M4_PHASE4_MERIT_REPUTATION_STATE_KEY;
        if !self.state.module_states.is_empty() {
            pay_lookup(self.state.module_states.len(), key, self.ctx)?;
        }
        if !self.state.module_states.is_empty()
            && let Some(raw) = self.state.module_states.get(key)
            && !raw.is_empty()
        {
            let dec_bytes = raw
                .len()
                .checked_mul(16)
                .and_then(|n| n.checked_add(4096))
                .ok_or(PagedActionError::Invalid(CAPACITY))?;
            let _dec_mem = self
                .ctx
                .memory_budget()
                .reserve(dec_bytes, MemoryClass::Ordinary)?;
            for ch in raw.chunks(256) {
                self.ctx
                    .charge_work(1 + (ch.len() as u64).div_ceil(32), ch.len() as u64)?;
            }
            if let Ok(mut ledger) = serde_json::from_slice::<
                oasis7_world_state::merit_reputation_tracks::MeritReputationLedgerV1,
            >(raw)
                && ledger.mode.is_active()
            {
                let n = ledger
                    .transfer_legs
                    .len()
                    .saturating_add(ledger.sc31_charter_samples.len())
                    .saturating_add(ledger.corridor_samples.len());
                let eval_bytes = n
                    .checked_mul(384)
                    .and_then(|v| v.checked_add(id.len().saturating_add(4096)))
                    .ok_or(PagedActionError::Invalid(CAPACITY))?;
                let _eval_mem = self
                    .ctx
                    .memory_budget()
                    .reserve(eval_bytes, MemoryClass::Ordinary)?;
                let g = oasis7_world_state::merit_reputation_tracks::authoritative_principal_tenure_generation_with(self.state, &ledger, id, &mut |v, b| self.ctx.charge_work(v, b))?;
                ledger.principal_tenure_generations.insert(id.into(), g);
                if let Ok(rep) = ledger.evaluate_agent_acquisition_qualification_metered_v1(
                    id,
                    self.eval_tick.saturating_add(1),
                    None,
                    None,
                    &mut |v, b| self.ctx.charge_work(v, b),
                )? {
                    return Ok(rep.acquisition_reputation_units_v1());
                }
            }
        }
        // A contract earlier in this Tick can change the tier and cap.
        self.contracts.current_reputation(id, self.ctx)
    }
    fn funding(&mut self, id: &str) -> Result<ClaimFunding> {
        let account = latest_token_account(self.tokens, self.state, self.staged, id, self.ctx)?;
        let active_grant = match self.tokens.accepted_grant(id, self.ctx)? {
            Some(grant) => Some(grant),
            None => latest(
                &self.state.restricted_starter_claim_grants,
                self.staged.grants,
                id,
                self.ctx,
            )?,
        }
        .is_some_and(|row| row.status == RestrictedStarterClaimGrantStatus::Issued);
        let liveops = latest_treasury(self.tokens, LIVEOPS, self.staged.liveops_balance, self.ctx)?;
        Ok(ClaimFunding {
            liquid: account.map_or(0, |row| row.liquid_balance),
            restricted: account.map_or(0, |row| row.restricted_starter_claim_balance),
            active_grant,
            liveops,
        })
    }
}

fn rejection<C: FnMut() -> bool>(
    action_id: u64,
    denial: Denial<'_>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent> {
    let (note, _fee) = match denial {
        Denial::MissingAgent(agent_id) => {
            return Ok(ctx.construct_tick_domain_event_body(
                DomainEventParts::ActionRejected {
                    action_id,
                    reason: RejectReasonParts::AgentNotFound { agent_id },
                },
                maximum,
            )?);
        }
        Denial::Fixed(reason) => {
            paid_diagnostic::prepare(format_args!("{reason}"), 0, maximum, CAPACITY, ctx)?
        }
        Denial::AlreadyClaimed(target) => paid_diagnostic::prepare(
            format_args!("agent already claimed: target_agent_id={target}"),
            0,
            maximum,
            CAPACITY,
            ctx,
        )?,
        Denial::Industrial(reason) => paid_diagnostic::prepare(
            format_args!("ResourceBalanceInvalid {{ reason: {reason:?} }}"),
            0,
            maximum,
            CAPACITY,
            ctx,
        )?,
        Denial::Quote { agent, reason } => {
            let (text, _text_fee) = paid_diagnostic::prepare(
                format_args!("agent claim quote unavailable: claimer={agent} reason={reason}"),
                0,
                maximum,
                CAPACITY,
                ctx,
            )?;
            paid_diagnostic::prepare(
                format_args!("claim agent rejected: ResourceBalanceInvalid {{ reason: {text:?} }}"),
                0,
                maximum,
                CAPACITY,
                ctx,
            )?
        }
        Denial::Funding(reason) => paid_diagnostic::prepare(
            format_args!("claim agent rejected: restricted/liquid funding unavailable: {reason}"),
            0,
            maximum,
            CAPACITY,
            ctx,
        )?,
    };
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

fn acquire_body<C: FnMut() -> bool>(
    decision: &ClaimAcquisition<'_>,
    owner_auth_nonce: Option<u64>,
    epoch: u64,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent> {
    let quote = &decision.quote;
    Ok(ctx.construct_tick_domain_event_body(
        DomainEventParts::AgentClaimed {
            acquisition_contract_version: 1,
            claimer_agent_id: decision.claimer,
            target_agent_id: decision.target,
            reputation_tier: quote.reputation_tier,
            slot_index: quote.slot_index,
            activation_fee_amount: quote.activation_fee_amount,
            activation_fee_burn_amount: quote.activation_fee_burn_amount,
            activation_fee_treasury_amount: quote.activation_fee_treasury_amount,
            claim_bond_amount: quote.claim_bond_amount,
            upfront_restricted_spent_amount: decision.funding.upfront.restricted_amount,
            upfront_liquid_spent_amount: decision.funding.upfront.liquid_amount,
            auto_issued_restricted_amount: decision.auto_restricted,
            auto_issued_restricted_source_treasury_bucket_id: decision.restricted_source(),
            claim_bond_locked_restricted_amount: decision.funding.claim_bond.restricted_amount,
            claim_bond_locked_liquid_amount: decision.funding.claim_bond.liquid_amount,
            upkeep_per_epoch: quote.upkeep_per_epoch,
            claimed_at_epoch: epoch,
            upkeep_paid_through_epoch: epoch,
            release_cooldown_epochs: quote.release_cooldown_epochs,
            grace_epochs: quote.grace_epochs,
            idle_warning_epochs: quote.idle_warning_epochs,
            forced_idle_reclaim_epochs: quote.forced_idle_reclaim_epochs,
            forced_reclaim_penalty_bps: quote.forced_reclaim_penalty_bps,
            owner_account_id: decision
                .owner_account
                .as_ref()
                .map(CanonicalOwnerAccountBuf::as_str),
            owner_auth_nonce: &owner_auth_nonce,
        },
        maximum,
    )?)
}

pub(super) struct ClaimAcquisitionRejection<'a> {
    front: &'a FrontData,
    reason: &'a RejectReason,
}

impl ClaimAcquisitionRejection<'_> {
    pub(super) fn reason_for(&self, front: &FrontData) -> Option<&RejectReason> {
        std::ptr::eq(self.front, front).then_some(self.reason)
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    #[cfg(test)]
    pub(super) fn claim_occupancy_for_test(
        &self,
        owner: &str,
        target: &str,
    ) -> Result<(usize, usize, bool)> {
        self.contribute(|ctx| {
            let joined = PriorClaimStages::prepare(
                &self.organization,
                &self.claims,
                &self.starter_claims,
                Default::default(),
                ctx,
            )?;
            let memory = ctx.memory_budget().clone();
            let mut charge = |visits, bytes| ctx.charge_work(visits, bytes);
            let mut meter = ClaimAcquisitionMeter::new(&mut charge, Some(&memory));
            let read =
                ClaimAcquisitionRead::new(&self.agents.projection_base().state, joined.view());
            let shape = read.bound_occupancy(owner, target, &mut meter)?.unwrap();
            Ok((
                shape.quote_count,
                shape.capacity_count,
                shape.creates_identity,
            ))
        })
    }
    // dark: #8600
    pub(super) fn publish_claim_acquisition<'front>(
        &mut self,
        front: &'front FrontData,
        settled: SettledRuleAction<'front>,
        maximum: usize,
    ) -> Result<Option<(PublishedActionResult, RuleActionOrigin<'front>)>> {
        let selected = self.admitted_rule_action(front, &settled)?;
        let Some((body, writes)) = self.prepare_acquisition_transition(
            selected,
            AcquisitionStages::default(),
            maximum,
            |_, _| Ok(true),
        )?
        else {
            return Ok(None);
        };
        let origin = settled.into_origin();
        if let Some(accepted) = self.prepare_front_accepted(front, maximum)? {
            self.publish_action_outcome(front, accepted, maximum)?;
        }
        self.ensure_tick_journal_stage()?;
        let stage = self
            .commands
            .stage
            .as_ref()
            .expect("admitted claim acquisition Stage");
        let index = self.contribute(|ctx| {
            ctx.charge_work(1, size_of::<usize>() as u64)?;
            Ok(stage.private_event_count())
        })?;
        let Some(writes) = writes else {
            let rejection = self.contribute(|ctx| {
                ctx.charge_work(3, size_of::<u64>() as u64)?;
                match body.value() {
                    DomainEvent::ActionRejected { action_id, reason }
                        if *action_id == front.original.id =>
                    {
                        Ok(ClaimAcquisitionRejection { front, reason })
                    }
                    _ => Err(PagedActionError::Invalid(
                        "native claim acquisition refusal",
                    )),
                }
            })?;
            let outcome = self.prepare_claim_acquisition_rejected(front, &rejection, maximum)?;
            drop(body);
            let id = self.publish_action_outcome(front, outcome, maximum)?;
            return Ok(Some((PublishedActionResult { id, index }, origin)));
        };
        let cause = CausedBy::Action(front.original.id);
        let meta = TickEventMeta {
            caused_by: Some(&cause),
            ..stage.module_event_metadata()
        };
        let (event, mailbox) = self.contribute(|ctx| {
            ctx.charge_work(2, 0)?;
            let recipient = body
                .value()
                .agent_id()
                .ok_or(PagedActionError::Invalid("claim acquisition recipient"))?;
            let mailbox = self
                .agents
                .prepare_mailbox_data(recipient, body.value(), maximum, ctx)?
                .ok_or(PagedActionError::Invalid("claim acquisition actor missing"))?;
            let event = ctx.wrap_tick_domain_event(meta, body, maximum)?;
            Ok((event, mailbox))
        })?;
        let id = self
            .commands
            .stage
            .as_mut()
            .expect("admitted claim acquisition Stage")
            .append_indexed_claim_acquisition(self.control, front.original.id, event)?;
        self.install_acquisition(writes);
        mailbox.apply(&mut self.agents);
        Ok(Some((PublishedActionResult { id, index }, origin)))
    }

    /// Prepare native acquisition and every monetary/control write, then
    /// submit them for exactly one accepted FIFO position.
    // dark: #8600
    pub(super) fn contribute_claim_acquisition(
        &mut self,
        front: &FrontData,
        staged: AcquisitionStages<'_>,
        maximum: usize,
        admit: impl FnOnce(&OwnedTickDomainEvent, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        self.contribute(|ctx| {
            if !front.original.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid(CAPACITY));
            }
            Ok(())
        })?;
        let prepared =
            self.prepare_acquisition_transition(&front.original, staged, maximum, admit)?;
        let Some((event, writes)) = prepared else {
            return Ok(None);
        };
        if let Some(writes) = writes {
            self.install_acquisition(writes);
        }
        Ok(Some(event))
    }

    fn prepare_acquisition_transition(
        &self,
        selected: &crate::ActionEnvelope,
        staged: AcquisitionStages<'_>,
        maximum: usize,
        admit: impl FnOnce(&OwnedTickDomainEvent, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<Option<(OwnedTickDomainEvent, Option<PreparedClaimWrites>)>> {
        let now = self.clock.time();
        self.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            if !matches!(&selected.action, Action::ClaimAgent { .. }) {
                return Ok(None);
            }

            let world = self.agents.projection_base();
            let joined = PriorClaimStages::prepare(
                &self.organization,
                &self.claims,
                &self.starter_claims,
                staged.claims,
                ctx,
            )?;
            let mut read = PaidAcquisition {
                actors: &self.agents,
                contracts: &self.contracts,
                state: &world.state,
                eval_tick: now,
                tokens: &self.starter_claims,
                staged: AcquisitionStages {
                    claims: joined.view(),
                    ..staged
                },
                ctx,
            };
            let Some(event) = prepare_quote(
                selected,
                world.bound_main_token_chain_id(),
                world.bft_governance_parent.is_some(),
                world.governance_epoch_for_time(now),
                maximum,
                &mut read,
            )?
            else {
                return Ok(None);
            };
            let (event, writes) = match prepare_writes(
                &mut read,
                &self.claims,
                &self.materials,
                (selected.id, event.value()),
                now,
                maximum,
            )? {
                Ok(writes) => (event, writes),
                Err(rejection) => (rejection, None),
            };
            Ok(admit(&event, read.ctx)?.then_some((event, writes)))
        })
    }

    fn install_acquisition(&mut self, writes: PreparedClaimWrites) {
        writes.claim.apply(&mut self.claims);
        writes.tokens.apply(&mut self.starter_claims);
        if let Some(nonce) = writes.nonce {
            nonce.apply(&mut self.starter_claims);
        }
        writes.actor.apply(&mut self.agents);
        writes.materials.apply(&mut self.materials);
    }

    #[cfg(test)]
    pub(super) fn prepare_claim_acquisition(
        &self,
        front: &FrontData,
        staged: AcquisitionStages<'_>,
        maximum: usize,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        self.contribute(|ctx| {
            let world = self.agents.projection_base();
            let mut read = PaidAcquisition {
                actors: &self.agents,
                contracts: &self.contracts,
                state: &world.state,
                eval_tick: self.clock.time(),
                tokens: &self.starter_claims,
                staged,
                ctx,
            };
            if !front.original.uses_budget(read.ctx.memory_budget()) {
                return Err(PagedActionError::Invalid(CAPACITY));
            }
            prepare_quote(
                &front.original,
                world.bound_main_token_chain_id(),
                world.bft_governance_parent.is_some(),
                world.governance_epoch_for_time(self.clock.time()),
                maximum,
                &mut read,
            )
        })
    }
}

fn auth_rejection<C: FnMut() -> bool>(
    action_id: u64,
    reason: &str,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent> {
    let (note, _fee) = paid_diagnostic::prepare(
        format_args!("claim agent auth rejected: {reason}"),
        0,
        maximum,
        CAPACITY,
        ctx,
    )?;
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

fn prepare_quote<C: FnMut() -> bool>(
    selected: &crate::ActionEnvelope,
    expected_chain_id: Option<&str>,
    require_auth: bool,
    epoch: u64,
    maximum: usize,
    read: &mut PaidAcquisition<'_, '_, '_, '_, C>,
) -> Result<Option<OwnedTickDomainEvent>> {
    read.ctx.qualify_owned_control_allocations()?;
    let Action::ClaimAgent {
        claimer_agent_id,
        target_agent_id,
        ..
    } = &selected.action
    else {
        return Ok(None);
    };
    // Quote/funding helpers have diagnostics made of fixed text and bounded
    // integers. Dynamic event wording is metered separately.
    let _diagnostic = read
        .ctx
        .memory_budget()
        .reserve(1024, MemoryClass::Ordinary)?;
    let mut nonce_error: Option<PagedActionError> = None;
    let verified_auth = match verify_inline_claim_or_release_auth(
        &selected.action,
        expected_chain_id,
        require_auth,
        |nonce_key| match read.tokens.transfer_nonce(nonce_key, read.ctx) {
            Ok(last) => Ok(last),
            Err(err) => {
                nonce_error = Some(err);
                Err("paged_nonce_read_failed".into())
            }
        },
    ) {
        Ok(auth) => auth,
        Err(reason) => {
            if let Some(err) = nonce_error {
                return Err(err);
            }
            return Ok(Some(auth_rejection(
                selected.id,
                &reason,
                maximum,
                read.ctx,
            )?));
        }
    };
    let explicit_owner = verified_auth.as_ref().map(|a| a.owner_account);
    let auth_nonce = verified_auth.as_ref().map(|a| a.nonce);
    let event = match decide_acquisition(claimer_agent_id, target_agent_id, explicit_owner, read)? {
        Ok(decision) => acquire_body(&decision, auth_nonce, epoch, maximum, read.ctx)?,
        Err(denial) => rejection(selected.id, denial, maximum, read.ctx)?,
    };
    Ok(Some(event))
}

fn latest_token_account<'a, C: FnMut() -> bool>(
    tokens: &'a StarterRows<'_>,
    state: &'a WorldState,
    staged: AcquisitionStages<'a>,
    key: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<&'a MainTokenAccountBalance>> {
    if let Some(account) = tokens.accepted_account(key, ctx)? {
        return Ok(Some(account));
    }
    latest(&state.main_token_balances, staged.accounts, key, ctx)
}

fn latest_treasury<C: FnMut() -> bool>(
    tokens: &StarterRows<'_>,
    key: &str,
    earlier: Option<u128>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<u128> {
    ctx.charge_work(1, key.len() as u64)?;
    match tokens.accepted_treasury(key).or(earlier) {
        Some(balance) => Ok(balance),
        None => tokens.treasury(key, ctx),
    }
}

struct PriorClaimStages<'row> {
    claims: Vec<(&'row str, Option<&'row AgentClaimState>)>,
    starters: Vec<(&'row str, Option<&'row StarterOcClaimState>)>,
    orders: Vec<(
        &'row str,
        Option<&'row oasis7_world_state::world_rules::AgentIndustrialOrderV1>,
    )>,
    _fee: MemoryReservation,
}

impl<'row> PriorClaimStages<'row> {
    fn prepare<C: FnMut() -> bool>(
        organization: &'row super::organization::OrganizationRows<'_>,
        claims: &'row ClaimRows<'_>,
        starters: &'row StarterRows<'_>,
        earlier: ClaimAcquisitionStages<'row>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self> {
        let capacity = || PagedActionError::Invalid(CAPACITY);
        let count = claims
            .claim_stage_count()
            .checked_add(earlier.claims.len())
            .ok_or_else(capacity)?;
        let starter_count = starters
            .starter_stage_count()
            .checked_add(earlier.starter_claims.len())
            .ok_or_else(capacity)?;
        let order_count = earlier
            .orders
            .len()
            .checked_add(organization.input_position())
            .ok_or_else(capacity)?;
        let order_bytes = order_count
            .checked_mul(size_of::<(
                &str,
                Option<&oasis7_world_state::world_rules::AgentIndustrialOrderV1>,
            )>())
            .ok_or_else(capacity)?;
        let bytes = count
            .checked_mul(size_of::<(&str, Option<&AgentClaimState>)>())
            .and_then(|n| n.checked_add(order_bytes))
            .zip(starter_count.checked_mul(size_of::<(&str, Option<&StarterOcClaimState>)>()))
            .and_then(|(claims, starters)| claims.checked_add(starters))
            .ok_or_else(capacity)?;
        ctx.charge_work(1, bytes as u64)?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let mut orders = Vec::with_capacity(order_count);
        orders.extend_from_slice(earlier.orders);
        organization.append_orders(&mut orders, ctx)?;
        let mut claim_rows = Vec::with_capacity(count);
        claim_rows.extend_from_slice(earlier.claims);
        claims.append_claim_stages(&mut claim_rows, ctx)?;
        let mut starter_rows = Vec::with_capacity(starter_count);
        starter_rows.extend_from_slice(earlier.starter_claims);
        starters.append_starter_stages(&mut starter_rows, ctx)?;
        Ok(Self {
            claims: claim_rows,
            starters: starter_rows,
            orders,
            _fee: fee,
        })
    }

    fn view(&self) -> ClaimAcquisitionStages<'_> {
        ClaimAcquisitionStages {
            claims: &self.claims,
            starter_claims: &self.starters,
            orders: &self.orders,
        }
    }
}

struct PreparedClaimWrites {
    claim: PreparedAcquiredClaim,
    tokens: PreparedTokens,
    nonce: Option<PreparedTransferNonce>,
    actor: PreparedBuildActor,
    materials: PreparedBuildMaterials,
}

fn replay_rejection<C: FnMut() -> bool>(
    id: u64,
    reason: impl std::fmt::Display,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent> {
    let (reason, _reason_fee) =
        paid_diagnostic::prepare(format_args!("{reason}"), 0, maximum, CAPACITY, ctx)?;
    let (note, _note_fee) = paid_diagnostic::prepare(
        format_args!("claim agent rejected: ResourceBalanceInvalid {{ reason: {reason:?} }}"),
        0,
        maximum,
        CAPACITY,
        ctx,
    )?;
    Ok(ctx.construct_tick_domain_event_body(
        DomainEventParts::ActionRejected {
            action_id: id,
            reason: RejectReasonParts::RuleDenied {
                notes: TickTextList::Texts(&[&note]),
            },
        },
        maximum,
    )?)
}

fn prepare_writes<C: FnMut() -> bool>(
    read: &mut PaidAcquisition<'_, '_, '_, '_, C>,
    claims: &ClaimRows<'_>,
    materials: &MaterialRows<'_>,
    (id, event): (u64, &DomainEvent),
    now: WorldTime,
    maximum: usize,
) -> Result<std::result::Result<Option<PreparedClaimWrites>, OwnedTickDomainEvent>> {
    use crate::MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL as ECOSYSTEM;
    let DomainEvent::AgentClaimed {
        claimer_agent_id: actor,
        target_agent_id: target,
        auto_issued_restricted_source_treasury_bucket_id: bond_source,
        owner_account_id,
        owner_auth_nonce,
        ..
    } = event
    else {
        return Ok(Ok(None));
    };
    let funding_key = owner_account_id.as_deref().unwrap_or(actor.as_str());
    // The just-prepared native body already matched all existence, target,
    // supplier, owner and exact quote gates against this same immutable view.
    // Raw recorded replay separately requires delivered provenance.
    let delivered = read.read(|view, meter| view.delivered(target, meter))?;
    if !delivered && (read.owned(actor)? > 0 || actor != target && read.bound(actor)?) {
        return Ok(Err(replay_rejection(
            id,
            "additional_agent_requires_industrial_delivery",
            maximum,
            read.ctx,
        )?));
    }
    let latest_sequence = match claims.accepted_sequence(target, read.ctx)? {
        Some(sequence) => sequence,
        None => latest(
            &read.state.agent_claim_acquisition_sequences,
            read.staged.sequences,
            target,
            read.ctx,
        )?
        .copied()
        .unwrap_or_default(),
    };
    let Some(sequence) = latest_sequence.checked_add(1) else {
        return Ok(Err(replay_rejection(
            id,
            "agent_claim_acquisition_sequence_overflow",
            maximum,
            read.ctx,
        )?));
    };
    let account =
        latest_token_account(read.tokens, read.state, read.staged, funding_key, read.ctx)?;
    let liveops = latest_treasury(read.tokens, LIVEOPS, read.staged.liveops_balance, read.ctx)?;
    let ecosystem = latest_treasury(
        read.tokens,
        ECOSYSTEM,
        read.staged.ecosystem_balance,
        read.ctx,
    )?;
    let active_restricted_grant = match read.tokens.accepted_grant(funding_key, read.ctx)? {
        Some(grant) => Some(grant),
        None => latest(
            &read.state.restricted_starter_claim_grants,
            read.staged.grants,
            funding_key,
            read.ctx,
        )?,
    }
    .is_some_and(|row| row.status == RestrictedStarterClaimGrantStatus::Issued);
    let supply = match read.tokens.accepted_supply().or(read.staged.supply) {
        Some(supply) => supply,
        None => read.tokens.supply(read.ctx)?,
    };
    let token = match prepare_agent_claim_monetary_replay(
        event,
        ClaimMonetaryRead {
            account,
            supply,
            liveops,
            ecosystem,
            active_restricted_grant,
        },
    ) {
        Ok(token) => token,
        Err(reason) => return Ok(Err(replay_rejection(id, reason, maximum, read.ctx)?)),
    };

    let root = if delivered {
        // Do not return an unmetered row reference across the source adapter.
        let view = ClaimAcquisitionRead::new(read.state, read.staged.claims);
        let memory = read.ctx.memory_budget().clone();
        let mut charge = |visits, bytes| read.ctx.charge_work(visits, bytes);
        let root = view.starter(
            actor,
            &mut ClaimAcquisitionMeter::new(&mut charge, Some(&memory)),
        )?;
        read.ctx.charge_work(
            1,
            actor
                .len()
                .saturating_add(root.map_or(0, |row| row.agent_id.len())) as u64,
        )?;
        match acquisition_control_root(actor, root) {
            Ok(root) => Some(root),
            Err(reason) => return Ok(Err(replay_rejection(id, reason, maximum, read.ctx)?)),
        }
    } else {
        None
    };
    let mut owned = size_of::<AgentClaimState>();
    for bytes in [
        Some(actor.len()),
        Some(target.len()),
        owner_account_id.as_ref().map(String::len),
        bond_source.as_ref().map(String::len),
        root.map(|_| actor.len()),
        root.map(|root| root.player_id.len()),
        root.map(|_| 64),
    ]
    .into_iter()
    .flatten()
    {
        read.ctx.charge_work(1, bytes as u64)?;
        owned = owned
            .checked_add(bytes)
            .ok_or(PagedActionError::Invalid(CAPACITY))?;
    }
    let token_limit = maximum
        .checked_sub(owned)
        .ok_or(PagedActionError::Invalid(CAPACITY))?;
    let fee = read
        .ctx
        .memory_budget()
        .reserve(owned, MemoryClass::Ordinary)?;
    let control_source = if let Some(root) = root {
        let digest = match hash_json_with_work_v1(
            &acquisition_digest_preimage(event, sequence),
            &mut |visits, bytes| read.ctx.charge_work(visits, bytes),
        ) {
            Ok(digest) => digest,
            Err(JsonHashWorkErrorV1::Work(error)) => return Err(error.into()),
            Err(JsonHashWorkErrorV1::Codec(_)) => return Err(PagedActionError::Invalid(CAPACITY)),
        };
        Some(AgentClaimControlSourceV1 {
            acquisition_sequence: sequence,
            root_agent_id: actor.clone(),
            player_id: root.player_id.clone(),
            root_claimed_at: root.claimed_at,
            acquired_event_digest: digest,
        })
    } else {
        None
    };
    let claim =
        materialize_acquired_agent_claim(event, control_source).expect("native AgentClaimed");
    let claim = claims.prepare_acquired(
        target,
        claim,
        fee,
        sequence,
        read.staged.last_claim_epoch,
        read.ctx,
    )?;
    let tokens = read.tokens.prepare_token_write(
        ClaimTokenWrite {
            key: funding_key,
            account_id: funding_key,
            liquid: token.liquid,
            vested: token.vested,
            restricted: token.restricted,
            supply: token.supply,
            ecosystem: Some(token.ecosystem_after),
            liveops: token.liveops_after,
        },
        token_limit,
        read.ctx,
    )?;
    let nonce =
        if let (Some(acct), Some(auth_nonce)) = (owner_account_id.as_deref(), *owner_auth_nonce) {
            let Ok(nonce_key) = crate::main_token::main_token_controller_nonce_key(acct) else {
                return Ok(Err(replay_rejection(
                    id,
                    "invalid_agent_claim_owner_nonce_key",
                    maximum,
                    read.ctx,
                )?));
            };
            Some(
                read.tokens
                    .prepare_transfer_nonce(&nonce_key, auth_nonce, maximum, read.ctx)?,
            )
        } else {
            None
        };
    let actor = read
        .actors
        .prepare_build_actor(actor, None, now, read.ctx)?;
    let materials = materials.prepare_ledger_writes(
        &MaterialLedgerId::World,
        std::iter::empty,
        false,
        maximum,
        read.ctx,
    )?;
    Ok(Ok(Some(PreparedClaimWrites {
        claim,
        tokens,
        nonce,
        actor,
        materials,
    })))
}

#[cfg(test)]
#[path = "paged_tick_claim_acquisition_tests.rs"]
pub(super) mod tests;
