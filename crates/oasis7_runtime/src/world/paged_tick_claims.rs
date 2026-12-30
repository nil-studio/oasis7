//! Latest Claim rows and the paid native light release request.
use super::super::{Admitted, Update};
use super::{
    FrontData, PublishedActionResult, TickFrame,
    agents::{PreparedBuildActor, pay_lookup},
    build_factory::MapGrowth,
    materials::PreparedBuildMaterials,
    rule_settlement::{RuleActionOrigin, SettledRuleAction},
    starter_claims::PreparedTransferNonce,
};
use crate::world::{
    claim_acquisition_admission::{CanonicalOwnerAccountBuf, verify_inline_claim_or_release_auth},
    claim_release_admission::{ReleaseDenial, ReleaseRequest, decide_release},
    paged_actions::PagedActionError,
    paid_diagnostic,
};
use crate::{
    Action, ActionEnvelope, AgentClaimState, CausedBy, DomainEvent, MaterialLedgerId, RejectReason,
    WorldState,
};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, DomainEventParts, OwnedTickDomainEvent, RejectReasonParts, TickEventMeta,
    TickTextList,
};
use std::{collections::BTreeMap, mem::size_of};

#[path = "paged_tick_claim_roster.rs"]
pub(super) mod roster;
// dark: #8600
#[path = "paged_tick_claim_root.rs"]
pub(super) mod root;
#[cfg(test)]
#[cfg_attr(not(feature = "test_tier_full"), allow(unused_imports))]
pub(super) use roster::tests::with_owned_frame;
#[path = "paged_tick_claim_tombstones.rs"]
mod terminal;
use terminal::ClaimTombstones;
pub(super) use terminal::PreparedClaimDeletion;

type Result<T> = std::result::Result<T, PagedActionError>;
const CAPACITY: &str = "tick agent claim capacity or source pool";

/// The private publication receives every native due slot, then the marker,
/// including on a new epoch that emits no events.
// dark: #8600
pub(super) enum ClaimRosterStage<'a> {
    Due(&'a super::claim_due::PaidClaimDueEvents),
    Epoch { previous: u64, current: u64 },
}

pub(super) struct ClaimRows<'a> {
    base: &'a WorldState,
    rows: BTreeMap<String, Update<AgentClaimState>>,
    nodes: Option<MemoryReservation>,
    sequences: BTreeMap<String, Update<u64>>,
    sequence_nodes: Option<MemoryReservation>,
    tombstones: ClaimTombstones,
    last_epoch: Option<u64>,
    memory: MemoryBudget,
}

impl<'a> ClaimRows<'a> {
    pub(super) fn new(base: &'a WorldState, memory: &MemoryBudget) -> Self {
        Self {
            base,
            rows: BTreeMap::new(),
            nodes: None,
            sequences: BTreeMap::new(),
            sequence_nodes: None,
            tombstones: ClaimTombstones::default(),
            last_epoch: None,
            memory: memory.clone(),
        }
    }

    fn qualify<C: FnMut() -> bool>(&self, ctx: &mut ControlPageContext<'_, C>) -> Result<()> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(1, 0)?;
        if !self.memory.same_pool(ctx.memory_budget()) {
            return Err(PagedActionError::Invalid(CAPACITY));
        }
        Ok(())
    }

    pub(super) fn accepted_raw<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<(&str, &AgentClaimState)>> {
        self.qualify(ctx)?;
        pay_lookup(self.rows.len(), key, ctx)?;
        let row = self.rows.get_key_value(key);
        if row.is_some_and(|(_, row)| {
            !row.fee.uses_budget(ctx.memory_budget())
                || !row._key_fee.uses_budget(ctx.memory_budget())
        }) {
            return Err(PagedActionError::Invalid(CAPACITY));
        }
        Ok(row.map(|(key, row)| (key.as_str(), &row.value)))
    }

    pub(super) fn latest<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&AgentClaimState>> {
        if let Some((_, row)) = self.accepted_raw(key, ctx)? {
            return Ok(Some(row));
        }
        if self.tombstones.accepted(key, ctx)?.is_some() {
            return Ok(None);
        }
        pay_lookup(self.base.agent_claims.len(), key, ctx)?;
        Ok(self.base.agent_claims.get(key))
    }

    /// Borrow the accepted change immediately at this action's FIFO position.
    /// Native replay reads at the event target but writes at the row's ID.
    // dark: #8600
    pub(super) fn accepted_release<C: FnMut() -> bool>(
        &self,
        event_target: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<(&str, &AgentClaimState)>> {
        let Some(source) = self.latest(event_target, ctx)? else {
            return Ok(None);
        };
        self.accepted_raw(&source.target_agent_id, ctx)
    }

    pub(super) fn locked_restricted<C: FnMut() -> bool>(
        &self,
        owner: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool> {
        self.qualify(ctx)?;
        // An overwritten key may be visited twice. Only existence matters and
        // latest() resolves both replacements and terminal tombstones.
        for key in self.base.agent_claims.keys().chain(self.rows.keys()) {
            ctx.charge_work(2, owner.len() as u64)?;
            if self.latest(key, ctx)?.is_some_and(|row| {
                row.owner_account_id
                    .as_deref()
                    .unwrap_or(row.claim_owner_id.as_str())
                    == owner
                    && row.claim_bond_locked_restricted_amount != 0
            }) {
                return Ok(true);
            }
        }
        Ok(false)
    }
    pub(super) fn claim_stage_count(&self) -> usize {
        self.rows.len().saturating_add(self.tombstones.len())
    }

    pub(super) fn append_claim_stages<'row, C: FnMut() -> bool>(
        &'row self,
        stages: &mut Vec<(&'row str, Option<&'row AgentClaimState>)>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        self.qualify(ctx)?;
        if stages.capacity().saturating_sub(stages.len()) < self.claim_stage_count() {
            return Err(PagedActionError::Invalid(CAPACITY));
        }
        for (key, row) in &self.rows {
            ctx.charge_work(1, 0)?;
            if !row.fee.uses_budget(ctx.memory_budget())
                || !row._key_fee.uses_budget(ctx.memory_budget())
            {
                return Err(PagedActionError::Invalid(CAPACITY));
            }
            stages.push((key, Some(&row.value)));
        }
        self.tombstones.append(stages, ctx)?;
        Ok(())
    }

    pub(super) fn accepted_sequence<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<u64>> {
        self.qualify(ctx)?;
        pay_lookup(self.sequences.len(), key, ctx)?;
        if let Some(row) = self.sequences.get(key) {
            if !row.fee.uses_budget(ctx.memory_budget())
                || !row._key_fee.uses_budget(ctx.memory_budget())
            {
                return Err(PagedActionError::Invalid(CAPACITY));
            }
            return Ok(Some(row.value));
        }
        Ok(None)
    }

    pub(super) fn sequence<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<u64> {
        if let Some(sequence) = self.accepted_sequence(key, ctx)? {
            return Ok(sequence);
        }
        pay_lookup(self.base.agent_claim_acquisition_sequences.len(), key, ctx)?;
        Ok(self
            .base
            .agent_claim_acquisition_sequences
            .get(key)
            .copied()
            .unwrap_or_default())
    }

    pub(super) fn last_epoch<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<u64> {
        self.qualify(ctx)?;
        Ok(self
            .last_epoch
            .unwrap_or(self.base.agent_claim_last_processed_epoch))
    }

    pub(super) fn prepare_acquired<C: FnMut() -> bool>(
        &self,
        key: &str,
        claim: AgentClaimState,
        fee: MemoryReservation,
        sequence: u64,
        earlier_epoch: Option<u64>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedAcquiredClaim> {
        let last_epoch = self
            .last_epoch(ctx)?
            .max(earlier_epoch.unwrap_or_default())
            .max(claim.claimed_at_epoch);
        let claim = self.prepare_entry(key, claim, fee, ctx)?;
        let present = self.accepted_sequence(key, ctx)?.is_some();
        let count = self
            .sequences
            .len()
            .checked_add(usize::from(!present))
            .ok_or(PagedActionError::Invalid(CAPACITY))?;
        pay_lookup(count, key, ctx)?;
        let seq_growth =
            MapGrowth::prepare::<String, Update<u64>, _>(count, self.sequence_nodes.as_ref(), ctx)?;
        let fee = ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?;
        let sequence = Update::new(key, Admitted::new(sequence, fee), ctx)?;
        Ok(PreparedAcquiredClaim {
            claim,
            sequence,
            seq_growth,
            last_epoch,
        })
    }

    fn prepare_entry<C: FnMut() -> bool>(
        &self,
        key: &str,
        claim: AgentClaimState,
        fee: MemoryReservation,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedClaim> {
        let present = self.accepted_raw(key, ctx)?.is_some();
        let revive = self.tombstones.accepted(key, ctx)?.is_some();
        if revive {
            pay_lookup(self.tombstones.len(), key, ctx)?;
        }
        let count = self
            .rows
            .len()
            .checked_add(usize::from(!present))
            .ok_or(PagedActionError::Invalid(CAPACITY))?;
        pay_lookup(count, key, ctx)?;
        let growth = MapGrowth::prepare::<String, Update<AgentClaimState>, _>(
            count,
            self.nodes.as_ref(),
            ctx,
        )?;
        let update = Update::new(key, Admitted::new(claim, fee), ctx)?;
        Ok(PreparedClaim {
            update,
            growth,
            epoch: None,
            revive,
        })
    }

    fn prepare<C: FnMut() -> bool>(
        &self,
        request: &ReleaseRequest<'_>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedClaim> {
        let mut row = reserve_claim_row(request.claim, maximum, ctx)?;
        request.dates.apply(&mut row.value);
        self.prepare_entry(row.key, row.value, row.fee, ctx)
    }

    pub(super) fn prepare_due_row<C: FnMut() -> bool>(
        &self,
        row: PaidClaimRow<'_>,
        settled_at_epoch: Option<u64>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedClaim> {
        let mut prepared = self.prepare_entry(row.key, row.value, row.fee, ctx)?;
        if let Some(settled) = settled_at_epoch {
            prepared.epoch = Some(self.last_epoch(ctx)?.max(settled));
        }
        Ok(prepared)
    }
}

pub(super) struct PaidClaimRow<'a> {
    pub(super) value: AgentClaimState,
    key: &'a str,
    fee: MemoryReservation,
}

pub(super) fn reserve_claim_row<'a, C: FnMut() -> bool>(
    source: &'a AgentClaimState,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<PaidClaimRow<'a>> {
    let mut bytes = size_of::<AgentClaimState>();
    for text in [
        Some(source.target_agent_id.as_str()),
        Some(source.claim_owner_id.as_str()),
        source
            .claim_bond_restricted_source_treasury_bucket_id
            .as_deref(),
        source
            .control_source
            .as_ref()
            .map(|source| source.root_agent_id.as_str()),
        source
            .control_source
            .as_ref()
            .map(|source| source.player_id.as_str()),
        source
            .control_source
            .as_ref()
            .map(|source| source.acquired_event_digest.as_str()),
    ]
    .into_iter()
    .flatten()
    {
        ctx.charge_work(1, text.len() as u64)?;
        bytes = bytes
            .checked_add(text.len())
            .ok_or(PagedActionError::Invalid(CAPACITY))?;
    }
    if bytes > maximum {
        return Err(PagedActionError::Invalid(CAPACITY));
    }
    let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    Ok(PaidClaimRow {
        value: source.clone(),
        key: &source.target_agent_id,
        fee,
    })
}

pub(super) struct PreparedClaim {
    update: Update<AgentClaimState>,
    growth: MapGrowth,
    epoch: Option<u64>,
    revive: bool,
}

impl PreparedClaim {
    pub(super) fn apply(self, rows: &mut ClaimRows<'_>) {
        let Self {
            mut update,
            growth,
            epoch,
            revive,
        } = self;
        growth.apply(&mut rows.nodes);
        if revive {
            rows.tombstones.revive(&update.key);
        }
        rows.rows.insert(std::mem::take(&mut update.key), update);
        if let Some(epoch) = epoch {
            rows.last_epoch = Some(epoch);
        }
    }
}

pub(super) struct PreparedAcquiredClaim {
    claim: PreparedClaim,
    sequence: Update<u64>,
    seq_growth: MapGrowth,
    last_epoch: u64,
}

impl PreparedAcquiredClaim {
    pub(super) fn apply(self, rows: &mut ClaimRows<'_>) {
        let Self {
            claim,
            mut sequence,
            seq_growth,
            last_epoch,
        } = self;
        claim.apply(rows);
        seq_growth.apply(&mut rows.sequence_nodes);
        rows.sequences
            .insert(std::mem::take(&mut sequence.key), sequence);
        rows.last_epoch = Some(last_epoch);
    }
}

struct PreparedRelease {
    claim: PreparedClaim,
    nonce: Option<PreparedTransferNonce>,
    actor: PreparedBuildActor,
    materials: PreparedBuildMaterials,
}

pub(super) struct ClaimReleaseRejection<'a> {
    front: &'a FrontData,
    reason: &'a RejectReason,
}

impl ClaimReleaseRejection<'_> {
    pub(super) fn reason_for(&self, front: &FrontData) -> Option<&RejectReason> {
        std::ptr::eq(self.front, front).then_some(self.reason)
    }
}

fn reject<C: FnMut() -> bool>(
    action_id: u64,
    denial: ReleaseDenial<'_>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent> {
    let (note, _fee) = match denial {
        ReleaseDenial::MissingAgent(agent_id) => {
            return Ok(ctx.construct_tick_domain_event_body(
                DomainEventParts::ActionRejected {
                    action_id,
                    reason: RejectReasonParts::AgentNotFound { agent_id },
                },
                maximum,
            )?);
        }
        ReleaseDenial::Rule(rule) => {
            paid_diagnostic::prepare(format_args!("{rule}"), 0, maximum, CAPACITY, ctx)?
        }
        ReleaseDenial::Replay(reason) => {
            let (reason, _fee) =
                paid_diagnostic::prepare(format_args!("{reason}"), 0, maximum, CAPACITY, ctx)?;
            paid_diagnostic::prepare(
                format_args!(
                    "release agent claim rejected: ResourceBalanceInvalid {{ reason: {reason:?} }}"
                ),
                0,
                maximum,
                CAPACITY,
                ctx,
            )?
        }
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

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    fn prepare_claim_release(
        &self,
        selected: &ActionEnvelope,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<(OwnedTickDomainEvent, Option<PreparedRelease>)>> {
        let now = self.clock.time();
        self.claims.qualify(ctx)?;
        ctx.charge_work(1, size_of::<ActionEnvelope>() as u64)?;
        let Action::ReleaseAgentClaim {
            claimer_agent_id,
            target_agent_id,
            ..
        } = &selected.action
        else {
            return Ok(None);
        };
        let world = self.agents.projection_base();
        let mut nonce_error: Option<PagedActionError> = None;
        let verified_auth = match verify_inline_claim_or_release_auth(
            &selected.action,
            world.bound_main_token_chain_id(),
            world.bft_governance_parent.is_some()
                || world.release_security_policy().is_production_hardened(),
            |nonce_key| match self.starter_claims.transfer_nonce(nonce_key, ctx) {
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
                let (note, _fee) = paid_diagnostic::prepare(
                    format_args!("release agent claim auth rejected: {reason}"),
                    0,
                    maximum,
                    CAPACITY,
                    ctx,
                )?;
                let event = ctx.construct_tick_domain_event_body(
                    DomainEventParts::ActionRejected {
                        action_id: selected.id,
                        reason: RejectReasonParts::RuleDenied {
                            notes: TickTextList::Texts(&[&note]),
                        },
                    },
                    maximum,
                )?;
                return Ok(Some((event, None)));
            }
        };
        let decision = if self.agents.build_actor_exists(claimer_agent_id, ctx)? {
            let claim = self.claims.latest(target_agent_id, ctx)?;
            if let Some(row) = claim {
                ctx.charge_work(
                    2,
                    claimer_agent_id
                        .len()
                        .saturating_add(row.claim_owner_id.len()) as u64,
                )?;
            }
            let epoch = world.governance_epoch_for_time(now);
            decide_release(claimer_agent_id, target_agent_id, claim, epoch)
        } else {
            Err(ReleaseDenial::MissingAgent(claimer_agent_id))
        };
        let (event, writes) = match decision {
            Ok(request) => {
                if let Some(auth) = &verified_auth {
                    let expected_owner = match request.claim.owner_account_id.as_deref() {
                        Some(acct) => match CanonicalOwnerAccountBuf::from_account_id(acct) {
                            Ok(buf) => Some(buf),
                            Err(reason) => {
                                let (note, _fee) = paid_diagnostic::prepare(
                                    format_args!("release agent claim auth rejected: {reason}"),
                                    0,
                                    maximum,
                                    CAPACITY,
                                    ctx,
                                )?;
                                let event = ctx.construct_tick_domain_event_body(
                                    DomainEventParts::ActionRejected {
                                        action_id: selected.id,
                                        reason: RejectReasonParts::RuleDenied {
                                            notes: TickTextList::Texts(&[&note]),
                                        },
                                    },
                                    maximum,
                                )?;
                                return Ok(Some((event, None)));
                            }
                        },
                        None => {
                            let starter =
                                match self.starter_claims.accepted_raw(claimer_agent_id, ctx)? {
                                    Some((_, row)) => Some(row),
                                    None => {
                                        pay_lookup(
                                            world.state.starter_oc_claims.len(),
                                            claimer_agent_id,
                                            ctx,
                                        )?;
                                        world.state.starter_oc_claims.get(claimer_agent_id)
                                    }
                                };
                            match starter.and_then(|s| s.public_key.as_deref()) {
                                Some(pk) => match CanonicalOwnerAccountBuf::from_public_key(pk) {
                                    Ok(buf) => Some(buf),
                                    Err(reason) => {
                                        let (note, _fee) = paid_diagnostic::prepare(
                                            format_args!(
                                                "release agent claim auth rejected: {reason}"
                                            ),
                                            0,
                                            maximum,
                                            CAPACITY,
                                            ctx,
                                        )?;
                                        let event = ctx.construct_tick_domain_event_body(
                                            DomainEventParts::ActionRejected {
                                                action_id: selected.id,
                                                reason: RejectReasonParts::RuleDenied {
                                                    notes: TickTextList::Texts(&[&note]),
                                                },
                                            },
                                            maximum,
                                        )?;
                                        return Ok(Some((event, None)));
                                    }
                                },
                                None => None,
                            }
                        }
                    };
                    if let Some(expected) = expected_owner
                        && expected != auth.owner_account
                    {
                        let (note, _fee) = paid_diagnostic::prepare(
                            format_args!(
                                "release agent claim auth rejected: owner_account_id mismatch for target={target_agent_id} expected={} got={}",
                                expected.as_str(),
                                auth.owner_account.as_str()
                            ),
                            0,
                            maximum,
                            CAPACITY,
                            ctx,
                        )?;
                        let event = ctx.construct_tick_domain_event_body(
                            DomainEventParts::ActionRejected {
                                action_id: selected.id,
                                reason: RejectReasonParts::RuleDenied {
                                    notes: TickTextList::Texts(&[&note]),
                                },
                            },
                            maximum,
                        )?;
                        return Ok(Some((event, None)));
                    }
                }
                let auth_nonce = verified_auth.as_ref().map(|a| a.nonce);
                let event = ctx.construct_tick_domain_event_body(
                    DomainEventParts::AgentClaimReleaseRequested {
                        claimer_agent_id: request.claimer,
                        target_agent_id: request.target,
                        requested_at_epoch: request.dates.requested_at_epoch,
                        ready_at_epoch: request.dates.ready_at_epoch,
                        owner_account_id: verified_auth.as_ref().map(|a| a.owner_account.as_str()),
                        owner_auth_nonce: &auth_nonce,
                    },
                    maximum,
                )?;
                let nonce = match &verified_auth {
                    Some(auth) => Some(self.starter_claims.prepare_transfer_nonce(
                        &auth.nonce_key,
                        auth.nonce,
                        maximum,
                        ctx,
                    )?),
                    None => None,
                };
                let prepared = PreparedRelease {
                    claim: self.claims.prepare(&request, maximum, ctx)?,
                    nonce,
                    actor: self
                        .agents
                        .prepare_build_actor(request.claimer, None, now, ctx)?,
                    materials: self.materials.prepare_ledger_writes(
                        &MaterialLedgerId::World,
                        std::iter::empty,
                        false,
                        maximum,
                        ctx,
                    )?,
                };
                (event, Some(prepared))
            }
            Err(denial) => (reject(selected.id, denial, maximum, ctx)?, None),
        };
        Ok(Some((event, writes)))
    }

    fn install_claim_release(&mut self, writes: PreparedRelease) {
        writes.claim.apply(&mut self.claims);
        if let Some(nonce) = writes.nonce {
            nonce.apply(&mut self.starter_claims);
        }
        writes.actor.apply(&mut self.agents);
        writes.materials.apply(&mut self.materials);
    }

    #[cfg(test)]
    #[cfg_attr(not(feature = "test_tier_full"), allow(dead_code))]
    pub(super) fn contribute_claim_release(
        &mut self,
        front: &FrontData,
        maximum: usize,
        admit: impl FnOnce(&OwnedTickDomainEvent, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        let prepared = self.contribute(|ctx| {
            if !front.original.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid(CAPACITY));
            }
            let Some((event, writes)) =
                self.prepare_claim_release(&front.original, maximum, ctx)?
            else {
                return Ok(None);
            };
            Ok(admit(&event, ctx)?.then_some((event, writes)))
        })?;
        let Some((event, writes)) = prepared else {
            return Ok(None);
        };
        if let Some(writes) = writes {
            self.install_claim_release(writes);
        }
        Ok(Some(event))
    }

    // dark: #8600
    pub(super) fn publish_claim_release<'front>(
        &mut self,
        front: &'front FrontData,
        settled: SettledRuleAction<'front>,
        maximum: usize,
    ) -> Result<Option<(PublishedActionResult, RuleActionOrigin<'front>)>> {
        let selected = self.admitted_rule_action(front, &settled)?;
        let Some((body, writes)) =
            self.contribute(|ctx| self.prepare_claim_release(selected, maximum, ctx))?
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
            .expect("admitted claim release Stage");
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
                        Ok(ClaimReleaseRejection { front, reason })
                    }
                    _ => Err(PagedActionError::Invalid("native claim release refusal")),
                }
            })?;
            let outcome = self.prepare_claim_release_rejected(front, &rejection, maximum)?;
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
                .ok_or(PagedActionError::Invalid("claim release recipient"))?;
            let mailbox = self
                .agents
                .prepare_mailbox_data(recipient, body.value(), maximum, ctx)?
                .ok_or(PagedActionError::Invalid("claim release actor missing"))?;
            let event = ctx.wrap_tick_domain_event(meta, body, maximum)?;
            Ok((event, mailbox))
        })?;
        let id = self
            .commands
            .stage
            .as_mut()
            .expect("admitted claim release Stage")
            .append_indexed_claim_release(self.control, front.original.id, event)?;
        self.install_claim_release(writes);
        mailbox.apply(&mut self.agents);
        Ok(Some((PublishedActionResult { id, index }, origin)))
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_tick_claim_tests.rs"]
mod tests;
