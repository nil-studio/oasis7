//! Prepare and stage native gameplay proposals on the current paid Tick.
use super::super::{Admitted, Update};
use super::{
    FrontData, PublishedActionResult, TickFrame,
    agents::{PreparedBuildActor, pay_lookup},
    build_factory::MapGrowth,
    gameplay_votes::PreparedEmptyVote,
    rule_settlement::{RuleActionOrigin, SettledRuleAction},
};
use crate::world::gameplay_proposal_admission::{ProposalRequest, prepare_paid};
use crate::world::paged_actions::PagedActionError;
use crate::{
    Action, ActionEnvelope, CausedBy, DomainEvent, GovernanceProposalState,
    GovernanceProposalStatus, WorldState,
};
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation, ReservedValue};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, OwnedTickDomainEvent, OwnedTickEvent, TickEventMeta,
};
use oasis7_world_state::state::{TickGameplayFinalization, TickGameplayProposals};
use std::{collections::BTreeMap, mem::size_of, ops::Bound};

#[cfg(test)]
use oasis7_world_state::control_page_cbor::OwnedTickEnvelope;

type ProjectedRows<'a, T> = ReservedValue<Vec<(&'a str, &'a T)>>;

pub(super) struct ProjectedProposals<'a> {
    opened: ProjectedRows<'a, GovernanceProposalState>,
    finalized: ProjectedRows<'a, TickGameplayFinalization>,
}

impl ProjectedProposals<'_> {
    pub(super) fn fields(&self) -> TickGameplayProposals<'_> {
        TickGameplayProposals {
            opened: &self.opened,
            finalized: &self.finalized,
        }
    }
}

fn project_rows<'a, T, C: FnMut() -> bool>(
    rows: &'a BTreeMap<String, Update<T>>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ProjectedRows<'a, T>, PagedActionError> {
    let bytes = rows
        .len()
        .checked_mul(size_of::<(&str, &T)>())
        .ok_or_else(invalid)?;
    ctx.charge_work(1, bytes as u64)?;
    let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    let mut projected = Vec::with_capacity(rows.len());
    if projected.capacity() != rows.len() {
        return Err(invalid());
    }
    for (key, row) in rows {
        ctx.charge_work(8, (key.len() as u64).saturating_mul(16))?;
        if !row.fee.uses_budget(ctx.memory_budget())
            || !row._key_fee.uses_budget(ctx.memory_budget())
        {
            return Err(invalid());
        }
        projected.push((key.as_str(), &row.value));
    }
    Ok(fee.retain(projected))
}

pub(in crate::world) struct GameplayFinalizationPublication(OwnedTickEvent);
impl GameplayFinalizationPublication {
    pub(in crate::world) fn into_event(self) -> OwnedTickEvent {
        self.0
    }
}

fn invalid() -> PagedActionError {
    PagedActionError::Invalid("tick Gameplay proposal capacity or source")
}

pub(super) struct GameplayProposalRows<'a> {
    base: &'a WorldState,
    rows: BTreeMap<String, Update<GovernanceProposalState>>,
    nodes: Option<MemoryReservation>,
    pool: MemoryBudget,
    finalized: BTreeMap<String, Update<TickGameplayFinalization>>,
    finalized_nodes: Option<MemoryReservation>,
}

impl<'a> GameplayProposalRows<'a> {
    pub(super) fn new(base: &'a WorldState, pool: &MemoryBudget) -> Self {
        Self {
            base,
            rows: BTreeMap::new(),
            nodes: None,
            pool: pool.clone(),
            finalized: BTreeMap::new(),
            finalized_nodes: None,
        }
    }

    pub(super) fn latest<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&GovernanceProposalState>, PagedActionError> {
        if let Some(row) = self.latest_candidate(key, ctx)? {
            return Ok(Some(row));
        }
        pay_lookup(self.base.governance_proposals.len(), key, ctx)?;
        Ok(self.base.governance_proposals.get(key))
    }

    pub(super) fn latest_candidate<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&GovernanceProposalState>, PagedActionError> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(2, 0)?;
        if !self.pool.same_pool(ctx.memory_budget())
            || self
                .nodes
                .as_ref()
                .is_some_and(|fee| !fee.uses_budget(ctx.memory_budget()))
        {
            return Err(invalid());
        }
        pay_lookup(self.rows.len(), key, ctx)?;
        if let Some(row) = self.rows.get(key) {
            if !row.fee.uses_budget(ctx.memory_budget())
                || !row._key_fee.uses_budget(ctx.memory_budget())
            {
                return Err(invalid());
            }
            return Ok(Some(&row.value));
        }
        Ok(None)
    }

    pub(super) fn project<C: FnMut() -> bool>(
        &self,
        base: &WorldState,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<ProjectedProposals<'_>>, PagedActionError> {
        ctx.charge_work(1, 0)?;
        if !std::ptr::eq(self.base, base) || !self.pool.same_pool(ctx.memory_budget()) {
            return Err(invalid());
        }
        if self.rows.is_empty() && self.finalized.is_empty() {
            return Ok(None);
        }
        ctx.qualify_owned_control_allocations()?;
        if [self.nodes.as_ref(), self.finalized_nodes.as_ref()]
            .into_iter()
            .flatten()
            .any(|fee| !fee.uses_budget(ctx.memory_budget()))
        {
            return Err(invalid());
        }
        let bytes = self
            .rows
            .len()
            .checked_mul(size_of::<(&str, &GovernanceProposalState)>())
            .and_then(|opened| {
                self.finalized
                    .len()
                    .checked_mul(size_of::<(&str, &TickGameplayFinalization)>())?
                    .checked_add(opened)
            })
            .ok_or_else(invalid)?;
        if bytes > maximum {
            return Err(invalid());
        }
        let opened = project_rows(&self.rows, ctx)?;
        let finalized = project_rows(&self.finalized, ctx)?;
        // Both hash passes traverse the merged keys and count new entries.
        for key in base.governance_proposals.keys() {
            ctx.charge_work(8, (key.len() as u64).saturating_mul(16))?;
        }
        for (key, _) in opened.iter() {
            for _ in 0..6 {
                pay_lookup(base.governance_proposals.len(), key, ctx)?;
            }
        }
        Ok(Some(ProjectedProposals { opened, finalized }))
    }

    fn next_due<C: FnMut() -> bool>(
        &self,
        after: Option<&str>,
        now: u64,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<Admitted<String>>, PagedActionError> {
        ctx.qualify_owned_control_allocations()?;
        if !self.pool.same_pool(ctx.memory_budget())
            || self
                .nodes
                .as_ref()
                .is_some_and(|fee| !fee.uses_budget(ctx.memory_budget()))
        {
            return Err(invalid());
        }
        let retained = &self.base.governance_proposals;
        let bound = after.map_or(Bound::Unbounded, Bound::Excluded);
        if let Some(after) = after {
            pay_lookup(retained.len(), after, ctx)?;
            pay_lookup(self.rows.len(), after, ctx)?;
        }
        let mut retained = retained
            .range::<str, _>((bound, Bound::Unbounded))
            .peekable();
        let mut opened = self
            .rows
            .range::<str, _>((bound, Bound::Unbounded))
            .peekable();
        loop {
            ctx.charge_work(2, 0)?;
            let use_retained = match (retained.peek(), opened.peek()) {
                (Some((retained, _)), Some((opened, _))) => {
                    ctx.charge_work(
                        1,
                        (retained.len().min(opened.len()) as u64).saturating_mul(4),
                    )?;
                    if retained == opened {
                        return Err(invalid());
                    }
                    retained < opened
                }
                (Some(_), None) => true,
                (None, Some(_)) => false,
                (None, None) => return Ok(None),
            };
            let (key, row) = if use_retained {
                retained.next().expect("peeked retained proposal")
            } else {
                let (key, row) = opened.next().expect("peeked opened proposal");
                if !row.fee.uses_budget(ctx.memory_budget())
                    || !row._key_fee.uses_budget(ctx.memory_budget())
                {
                    return Err(invalid());
                }
                (key, &row.value)
            };
            if row.status == GovernanceProposalStatus::Open
                && row.closes_at <= now
                && !self.is_finalized(key, ctx)?
            {
                if key.len() > maximum {
                    return Err(invalid());
                }
                ctx.charge_work(1, key.len() as u64)?;
                let fee = ctx
                    .memory_budget()
                    .reserve(key.len(), MemoryClass::Ordinary)?;
                return Ok(Some(Admitted::new(key.clone(), fee)));
            }
        }
    }

    pub(super) fn is_finalized<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool, PagedActionError> {
        if self
            .finalized_nodes
            .as_ref()
            .is_some_and(|fee| !fee.uses_budget(ctx.memory_budget()))
        {
            return Err(invalid());
        }
        pay_lookup(self.finalized.len(), key, ctx)?;
        let Some(row) = self.finalized.get(key) else {
            return Ok(false);
        };
        if !row.fee.uses_budget(ctx.memory_budget())
            || !row._key_fee.uses_budget(ctx.memory_budget())
        {
            return Err(invalid());
        }
        Ok(true)
    }
}

/// The paid journal input from the selected original gameplay action.
pub(in crate::world) struct GameplayGovernancePublication {
    action_id: u64,
    event: OwnedTickEvent,
}

impl GameplayGovernancePublication {
    pub(in crate::world) fn into_stage_input(self) -> (u64, OwnedTickEvent) {
        (self.action_id, self.event)
    }
}

struct PreparedProposal {
    row: Update<GovernanceProposalState>,
    growth: MapGrowth,
    empty_vote: Option<PreparedEmptyVote>,
    activity: PreparedBuildActor,
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    #[cfg(test)]
    #[cfg_attr(not(feature = "test_tier_full"), allow(dead_code))]
    pub(super) fn prepare_gameplay_open_proposal(
        &self,
        front: &FrontData,
        selected: Option<&OwnedTickEnvelope>,
        maximum: usize,
    ) -> Result<Option<OwnedTickDomainEvent>, PagedActionError> {
        self.contribute(|ctx| {
            ctx.charge_work(2, 0)?;
            let action_id = front.original.id;
            if !front.original.uses_budget(ctx.memory_budget())
                || selected.is_some_and(|envelope| {
                    !envelope.uses_budget(ctx.memory_budget())
                        || envelope.envelope().id != action_id
                })
            {
                return Err(PagedActionError::Invalid(
                    "governance proposal selected original",
                ));
            }
            Ok(())
        })?;
        self.prepare_gameplay_proposal_event(
            selected.map_or(&*front.original, OwnedTickEnvelope::envelope),
            maximum,
        )
    }

    fn prepare_gameplay_proposal_event(
        &self,
        selected: &ActionEnvelope,
        maximum: usize,
    ) -> Result<Option<OwnedTickDomainEvent>, PagedActionError> {
        let Some(input) = ProposalRequest::from_action(selected.id, &selected.action) else {
            return Ok(None);
        };
        self.contribute(|ctx| {
            prepare_paid(
                input,
                self.clock.time(),
                maximum,
                |actor, ctx| self.agents.build_actor_exists(actor, ctx),
                |key, ctx| Ok(self.gameplay_proposals.latest(key, ctx)?.is_some()),
                ctx,
            )
            .map(Some)
        })
    }

    /// Carry one accepted native proposal and its opening electorate across
    /// admission. A later vote sees the exact owned candidate row.
    #[cfg(test)]
    #[cfg_attr(not(feature = "test_tier_full"), allow(dead_code))]
    pub(super) fn contribute_gameplay_open_proposal(
        &mut self,
        front: &FrontData,
        selected: Option<&OwnedTickEnvelope>,
        maximum: usize,
        admit: impl FnOnce(
            &OwnedTickDomainEvent,
            &mut ControlPageContext<'_, C>,
        ) -> Result<bool, PagedActionError>,
    ) -> Result<Option<OwnedTickDomainEvent>, PagedActionError> {
        let Some(event) = self.prepare_gameplay_open_proposal(front, selected, maximum)? else {
            return Ok(None);
        };
        let prepared = self.prepare_proposal_writes(&event, maximum)?;
        if !self.contribute(|ctx| admit(&event, ctx))? {
            return Ok(None);
        }
        if let Some(writes) = prepared {
            self.apply_gameplay_proposal(writes);
        }
        Ok(Some(event))
    }

    /// Publish native Open, Vote and ResolveCrisis from the original settled FIFO, retaining the
    /// paid proposal, electorate, vote and mailbox rows only after append.
    // dark: #8600
    pub(super) fn publish_gameplay_governance_action<'front>(
        &mut self,
        front: &'front FrontData,
        settled: SettledRuleAction<'front>,
        maximum: usize,
    ) -> Result<Option<(PublishedActionResult, RuleActionOrigin<'front>)>, PagedActionError> {
        let selected = self.admitted_rule_action(front, &settled)?;
        self.contribute(|ctx| {
            ctx.charge_work(2, size_of::<ActionEnvelope>() as u64)?;
            Ok(())
        })?;
        let mut policy = None;
        let mut crisis = None;
        let event = match &selected.action {
            Action::UpdateGameplayPolicy { .. } => {
                let event = self.prepare_gameplay_policy(selected, maximum)?;
                if let Some(body) = &event {
                    policy = self.prepare_gameplay_policy_writes(body, maximum)?;
                }
                event
            }
            Action::ResolveCrisis { .. } => {
                let (event, writes) = self.prepare_crisis(selected, maximum)?;
                crisis = writes;
                Some(event)
            }
            Action::OpenGovernanceProposal { .. } => {
                self.prepare_gameplay_proposal_event(selected, maximum)?
            }
            Action::CastGovernanceVote { .. } => self.prepare_gameplay_vote(selected, maximum)?,
            _ => None,
        };
        let Some(event) = event else {
            return Ok(None);
        };
        if let Some(accepted) = self.prepare_front_accepted(front, maximum)? {
            self.publish_action_outcome(front, accepted, maximum)?;
        }
        self.ensure_tick_journal_stage()?;
        self.contribute(|ctx| {
            ctx.charge_work(4, (2 * size_of::<u64>() + size_of::<usize>()) as u64)?;
            Ok(())
        })?;
        let (proposal, votes) = match event.value() {
            DomainEvent::GameplayPolicyUpdated { .. } if policy.is_some() => (None, None),
            DomainEvent::CrisisResolved { .. } if crisis.is_some() => (None, None),
            DomainEvent::GovernanceProposalOpened { .. } => {
                (self.prepare_proposal_writes(&event, maximum)?, None)
            }
            DomainEvent::GovernanceVoteCast { .. } => {
                (None, self.prepare_gameplay_vote_writes(&event, maximum)?)
            }
            DomainEvent::ActionRejected { action_id, .. } if *action_id == front.original.id => {
                (None, None)
            }
            _ => return self.contribute(|_| Err(invalid())),
        };
        let mailbox = self.contribute(|ctx| {
            event
                .value()
                .agent_id()
                .map(|agent| {
                    self.agents
                        .prepare_mailbox_data(agent, event.value(), maximum, ctx)
                })
                .transpose()
                .map(Option::flatten)
        })?;
        let control = self.control;
        let stage = self
            .commands
            .stage
            .as_mut()
            .expect("admitted Gameplay governance Stage");
        let index = stage.private_event_count();
        let cause = CausedBy::Action(front.original.id);
        let meta = TickEventMeta {
            caused_by: Some(&cause),
            ..stage.module_event_metadata()
        };
        let materials = &mut self.materials;
        let (event, normalization) = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    let wrapped = ctx.wrap_tick_domain_event(meta, event, maximum)?;
                    // An override may have no ActionAccepted normalization.
                    let normalization = policy
                        .is_some()
                        .then(|| materials.prepare_normalization(maximum, ctx))
                        .transpose()?;
                    Ok::<_, PagedActionError>((wrapped, normalization))
                })
            })
        })?;
        let original = GameplayGovernancePublication {
            action_id: front.original.id,
            event,
        };
        let id = stage.append_indexed_gameplay_governance_action(control, original)?;
        if let Some(materials) = normalization {
            materials.apply();
        }
        if let Some(writes) = policy {
            self.install_gameplay_policy(writes);
        }
        if let Some(writes) = crisis {
            self.install_crisis(writes);
        }
        if let Some(proposal) = proposal {
            self.apply_gameplay_proposal(proposal);
        }
        if let Some(votes) = votes {
            votes.apply(&mut self.gameplay_votes, &mut self.agents);
        }
        if let Some(mailbox) = mailbox {
            mailbox.apply(&mut self.agents);
        }
        Ok(Some((
            PublishedActionResult { id, index },
            settled.into_origin(),
        )))
    }

    // dark: #8600 terminal gameplay pass after ordinary FIFO actions.
    pub(super) fn publish_gameplay_finalizations(
        &mut self,
        maximum: usize,
    ) -> Result<(), PagedActionError> {
        let mut previous: Option<Admitted<String>> = None;
        loop {
            let next = self.contribute(|ctx| {
                if previous
                    .as_ref()
                    .is_some_and(|key| !key.fee.uses_budget(ctx.memory_budget()))
                {
                    return Err(invalid());
                }
                self.gameplay_proposals.next_due(
                    previous.as_ref().map(|key| key.value.as_str()),
                    self.clock.time(),
                    maximum,
                    ctx,
                )
            })?;
            let Some(next) = next else {
                return Ok(());
            };
            if self
                .publish_gameplay_finalization(&next.value, maximum)?
                .is_none()
            {
                return self.contribute(|_| Err(invalid()));
            }
            previous = Some(next);
        }
    }

    fn publish_gameplay_finalization(
        &mut self,
        proposal_key: &str,
        maximum: usize,
    ) -> Result<Option<u64>, PagedActionError> {
        let Some(event) = self.prepare_gameplay_finalization(proposal_key, maximum)? else {
            return Ok(None);
        };
        let DomainEvent::GovernanceProposalFinalized {
            proposal_key,
            winning_option,
            winning_weight,
            total_weight,
            passed,
        } = event.value()
        else {
            return self.contribute(|_| Err(invalid()));
        };
        let now = self.clock.time();
        let (mut row, growth, votes) = self.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let option_bytes = winning_option.as_ref().map_or(0, String::len);
            let bytes = size_of::<TickGameplayFinalization>()
                .checked_add(option_bytes)
                .ok_or_else(invalid)?;
            if bytes
                .checked_add(proposal_key.len())
                .is_none_or(|bytes| bytes > maximum)
            {
                return Err(invalid());
            }
            let count = self
                .gameplay_proposals
                .finalized
                .len()
                .checked_add(1)
                .ok_or_else(invalid)?;
            pay_lookup(count, proposal_key, ctx)?;
            let growth = MapGrowth::prepare::<String, Update<TickGameplayFinalization>, _>(
                count,
                self.gameplay_proposals.finalized_nodes.as_ref(),
                ctx,
            )?;
            ctx.charge_work(8, bytes as u64)?;
            let fee = ctx
                .memory_budget()
                .reserve(option_bytes, MemoryClass::Ordinary)?;
            let row = Update::new(
                proposal_key,
                Admitted::new(
                    TickGameplayFinalization {
                        status: if *passed {
                            GovernanceProposalStatus::Passed
                        } else {
                            GovernanceProposalStatus::Rejected
                        },
                        finalized_at: now,
                        winning_option: winning_option.clone(),
                        winning_weight: *winning_weight,
                        total_weight: *total_weight,
                    },
                    fee,
                ),
                ctx,
            )?;
            let votes = self
                .gameplay_votes
                .prepare_finalization(proposal_key, now, ctx)?;
            Ok((row, growth, votes))
        })?;
        self.ensure_tick_journal_stage()?;
        let stage = self
            .commands
            .stage
            .as_ref()
            .expect("gameplay finalization Stage");
        let meta = stage.module_event_metadata();
        let event = self.contribute(|ctx| Ok(ctx.wrap_tick_domain_event(meta, event, maximum)?))?;
        let id = self
            .commands
            .stage
            .as_mut()
            .expect("gameplay finalization Stage")
            .append_indexed_gameplay_finalization(
                self.control,
                GameplayFinalizationPublication(event),
            )?;

        let key = std::mem::take(&mut row.key);
        if let Some(votes) = votes {
            votes.apply(&key, now, &mut self.gameplay_votes);
        }
        growth.apply(&mut self.gameplay_proposals.finalized_nodes);
        self.gameplay_proposals.finalized.insert(key, row);
        Ok(Some(id))
    }

    fn apply_gameplay_proposal(&mut self, writes: PreparedProposal) {
        let PreparedProposal {
            mut row,
            growth,
            empty_vote,
            activity,
        } = writes;
        growth.apply(&mut self.gameplay_proposals.nodes);
        let prior = self
            .gameplay_proposals
            .rows
            .insert(std::mem::take(&mut row.key), row);
        debug_assert!(prior.is_none());
        if let Some(empty_vote) = empty_vote {
            empty_vote.apply(&mut self.gameplay_votes);
        }
        activity.apply(&mut self.agents);
    }

    fn prepare_proposal_writes(
        &self,
        event: &OwnedTickDomainEvent,
        maximum: usize,
    ) -> Result<Option<PreparedProposal>, PagedActionError> {
        self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            if !event.uses_budget(ctx.memory_budget()) {
                return Err(invalid());
            }
            Ok(())
        })?;
        let DomainEvent::GovernanceProposalOpened {
            proposer_agent_id,
            proposal_key,
            title,
            description,
            options,
            voting_window_ticks,
            closes_at,
            quorum_weight,
            pass_threshold_bps,
        } = event.value()
        else {
            return Ok(None);
        };
        let now = self.clock.time();
        self.prepare_gameplay_electorate_using(maximum, |vote_weight_snapshot, mut fee, ctx| {
            let fixed = options
                .len()
                .checked_mul(size_of::<String>())
                .and_then(|bytes| bytes.checked_add(size_of::<GovernanceProposalState>()))
                .ok_or_else(invalid)?;
            let text_bytes = [proposer_agent_id, proposal_key, title, description]
                .into_iter()
                .chain(options.iter())
                .try_fold(fixed, |bytes, text| {
                    ctx.charge_work(1, text.len() as u64)?;
                    bytes.checked_add(text.len()).ok_or_else(invalid)
                })?;
            if fee
                .bytes()
                .checked_add(text_bytes)
                .is_none_or(|bytes| bytes > maximum)
            {
                return Err(invalid());
            }
            let mut fields = ctx
                .memory_budget()
                .reserve(text_bytes, MemoryClass::Ordinary)?;
            fee.merge(&mut fields).map_err(|_| invalid())?;
            let row = GovernanceProposalState {
                proposal_key: proposal_key.clone(),
                proposer_agent_id: proposer_agent_id.clone(),
                title: title.clone(),
                description: description.clone(),
                options: options.clone(),
                voting_window_ticks: *voting_window_ticks,
                quorum_weight: *quorum_weight,
                pass_threshold_bps: *pass_threshold_bps,
                opened_at: now,
                closes_at: *closes_at,
                status: GovernanceProposalStatus::Open,
                finalized_at: None,
                winning_option: None,
                winning_weight: 0,
                total_weight_at_finalize: 0,
                snapshot_at_tick: now,
                vote_weight_snapshot,
            };
            let count = self
                .gameplay_proposals
                .rows
                .len()
                .checked_add(1)
                .ok_or_else(invalid)?;
            pay_lookup(count, proposal_key, ctx)?;
            let growth = MapGrowth::prepare::<String, Update<GovernanceProposalState>, _>(
                count,
                self.gameplay_proposals.nodes.as_ref(),
                ctx,
            )?;
            let row = Update::new(proposal_key, Admitted::new(row, fee), ctx)?;
            let empty_vote = self.gameplay_votes.prepare_empty(proposal_key, now, ctx)?;
            let activity = self
                .agents
                .prepare_build_actor(proposer_agent_id, None, now, ctx)?;
            Ok(Some(PreparedProposal {
                row,
                growth,
                empty_vote,
                activity,
            }))
        })
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
mod tests {
    use super::super::build_factory::tests::with_frame;
    use super::{CausedBy, ControlPageContext, GovernanceProposalStatus, MemoryClass};
    use crate::{Action, AgentCell, DomainEvent, World, WorldEventBody, agent_state::AgentState};
    use oasis7_agent_api::world_action::GeoPos;

    const MAX: usize = 1 << 20;

    fn request(proposer: &str, title: &str) -> Action {
        Action::OpenGovernanceProposal {
            proposer_agent_id: proposer.into(),
            proposal_key: " governance ".into(),
            title: title.into(),
            description: " details ".into(),
            options: vec![
                " later ".into(),
                "first".into(),
                " ".into(),
                "first ".into(),
            ],
            voting_window_ticks: 20,
            quorum_weight: 5,
            pass_threshold_bps: 9_000,
        }
    }

    #[test]
    fn original_proposal_admission_is_identical_under_the_paid_tick_clock() {
        let mut source = World::new();
        source.state.agents.insert(
            "actor".into(),
            AgentCell::new(AgentState::new("actor", GeoPos::new(0, 0, 0)), 0),
        );
        source.submit_action(request("absent", ""));
        source.submit_action(request("actor", ""));
        source.submit_action(request("actor", " title "));
        let mut hot = source.clone();
        with_frame(
            source,
            || false,
            |frame, _| {
                hot.state.time = frame.clock.time();
                for index in 0..3 {
                    let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                    let event = frame
                        .prepare_gameplay_open_proposal(&front, None, MAX)
                        .unwrap()
                        .unwrap();
                    let expected = hot.action_to_event(&front.original).unwrap();
                    assert_eq!(WorldEventBody::Domain(event.value().clone()), expected);
                    if index == 2 {
                        assert!(matches!(
                            event.value(),
                            DomainEvent::GovernanceProposalOpened { proposal_key, options, closes_at, .. }
                                if proposal_key == "governance" && options == &["first", "later"]
                                    && *closes_at == frame.clock.time() + 20
                        ));
                    }
                }
            },
        );
    }

    #[test]
    fn staged_gameplay_proposal_initializes_its_native_vote_row_and_lends_the_electorate() {
        let mut source = World::new();
        source.chain_resource_manifest.world_id = "gameplay-proposal-world".into();
        source.chain_resource_manifest.chain_id = "gameplay-proposal-chain".into();
        source.chain_resource_manifest.genesis_ref = Some("d".repeat(64));
        source.state.agents.insert(
            "actor".into(),
            AgentCell::new(AgentState::new("actor", GeoPos::new(0, 0, 0)), 0),
        );
        source.submit_action(request("actor", "title"));
        source.submit_action(request("actor", "duplicate"));
        source.submit_action(Action::CastGovernanceVote {
            voter_agent_id: "actor".into(),
            proposal_key: "governance".into(),
            option: "first".into(),
            weight: 3,
        });
        let mut hot = source.clone();
        with_frame(
            source,
            || false,
            |frame, memory| {
                hot.state.time = frame.clock.time();
                for index in 0..3 {
                    let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                    let expected = hot.action_to_event(&front.original).unwrap();
                    let actual = if index < 2 {
                        frame
                            .contribute_gameplay_open_proposal(&front, None, MAX, |_, _| Ok(true))
                            .unwrap()
                            .unwrap()
                    } else {
                        use super::super::gameplay_votes::GameplayProposalEvidence;
                        let mut stale = hot.state.governance_proposals["governance"].clone();
                        stale.status = GovernanceProposalStatus::Passed;
                        let hint = memory
                            .reserve(
                                size_of::<GameplayProposalEvidence<'_>>(),
                                MemoryClass::Ordinary,
                            )
                            .unwrap()
                            .retain(GameplayProposalEvidence {
                                outer_key: "governance",
                                proposal: &stale,
                            });
                        frame
                            .contribute_gameplay_vote(&front, Some(hint), MAX, |_, _| Ok(true))
                            .unwrap()
                            .unwrap()
                    };
                    match (index, actual.value()) {
                        (0, DomainEvent::GovernanceProposalOpened { .. })
                        | (2, DomainEvent::GovernanceVoteCast { .. }) => {
                            hot.state
                                .apply_domain_event(actual.value(), hot.state.time)
                                .unwrap();
                        }
                        (1, DomainEvent::ActionRejected { .. }) => {}
                        _ => panic!("unexpected native proposal or vote result"),
                    }
                    assert_eq!(WorldEventBody::Domain(actual.value().clone()), expected);
                    assert_eq!(
                        &*frame.prefix_state_root(8 << 20).unwrap(),
                        &hot.current_state_root_hash().unwrap()
                    );
                }
            },
        );
    }

    #[test]
    fn selected_ballots_match_hot_journal_mailbox_and_root() {
        exercise_gameplay_fifo(false);
    }

    #[test]
    fn selected_gameplay_open_and_vote_match_hot_journal_mailbox_and_root() {
        exercise_gameplay_fifo(true);
    }

    fn exercise_gameplay_fifo(open: bool) {
        use super::super::rule_frame::TickRulePrefix;
        use crate::world::capability_authorization_command_stage::RawCommandWorker;
        use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
        use std::{path::Path, sync::atomic::AtomicBool};

        let mut source = World::new();
        source.chain_resource_manifest.world_id = "gameplay-vote-world".into();
        source.chain_resource_manifest.chain_id = "gameplay-vote-chain".into();
        source.chain_resource_manifest.genesis_ref = Some("d".repeat(64));
        source.state.agents.insert(
            "actor".into(),
            AgentCell::new(AgentState::new("actor", GeoPos::new(0, 0, 0)), 0),
        );
        source.submit_action(Action::MoveAgent {
            agent_id: "actor".into(),
            to: GeoPos::new(2, 0, 0),
        });
        let override_action = if open {
            source.submit_action(request("actor", "Duplicate"));
            request("actor", "Original")
        } else {
            source
                .state
                .apply_domain_event(
                    &DomainEvent::GovernanceProposalOpened {
                        proposer_agent_id: "actor".into(),
                        proposal_key: "governance".into(),
                        title: "Original".into(),
                        description: String::new(),
                        options: vec!["first".into(), "later".into()],
                        voting_window_ticks: 20,
                        closes_at: 20,
                        quorum_weight: 5,
                        pass_threshold_bps: 9000,
                    },
                    0,
                )
                .unwrap();
            Action::CastGovernanceVote {
                voter_agent_id: "actor".into(),
                proposal_key: "governance".into(),
                option: "first".into(),
                weight: 1,
            }
        };
        // Native proposal setup reconciles compatibility materials. Seed the
        // mismatch afterwards so the first overridden action actually sees it.
        use oasis7_agent_api::world_action::MaterialLedgerId;
        source.state.materials.insert("old-ore".into(), 8);
        source.state.material_ledgers.insert(
            MaterialLedgerId::World,
            [("current-ore".into(), 13)].into_iter().collect(),
        );
        for (option, weight) in [("first", 3), ("unknown", 3), ("later", 2)] {
            source.submit_action(Action::CastGovernanceVote {
                voter_agent_id: "actor".into(),
                proposal_key: "governance".into(),
                option: option.into(),
                weight,
            });
        }
        let treasury = source.state.resources.clone();
        let mut hot = source.clone();
        with_frame(
            source,
            || false,
            |frame, _| {
                hot.state.time = frame.clock.time();
                let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
                let prefix = || TickRulePrefix {
                    treasury: &treasury,
                    read_reducer_state: &no_reducer,
                };
                let cancelled = AtomicBool::new(false);
                let mut worker = RawCommandWorker {
                    executable: WorkerExecutableV1::FixturePath(Path::new(
                        "no-gameplay-rule-module",
                    )),
                    limits: WorkerLimitsV1 {
                        address_space_bytes: MAX as u64,
                        max_request_bytes: MAX as u64,
                        max_output_bytes: MAX as u64,
                        wall_time_ms: 1000,
                    },
                    cancelled: &cancelled,
                    maximum_owned: MAX,
                };
                let count = if open { 5 } else { 4 };
                for index in 0..count {
                    let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                    let settled = if index == 0 {
                        let settled = frame
                            .settle_rule_override_for_test(
                                &front,
                                override_action.clone(),
                                &treasury,
                                MAX,
                            )
                            .unwrap();
                        hot.record_action_override(
                            crate::ActionOverrideRecord {
                                action_id: front.original.id,
                                original_action: front.original.action.clone(),
                                override_action: override_action.clone(),
                            },
                            Some(CausedBy::Action(front.original.id)),
                        )
                        .unwrap();
                        settled
                    } else {
                        frame
                            .run_and_settle_front_rule(&front, prefix(), &mut worker, &[], MAX)
                            .unwrap_or_else(|_| panic!("native Gameplay Rule admission"))
                    };
                    let selected = frame.admitted_rule_action(&front, &settled).unwrap();
                    let body = hot.action_to_event(selected).unwrap();
                    assert!(matches!(
                        (open, index, &body),
                        (
                            true,
                            0,
                            WorldEventBody::Domain(DomainEvent::GovernanceProposalOpened { .. })
                        ) | (
                            true,
                            1 | 3,
                            WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
                        ) | (
                            true,
                            2 | 4,
                            WorldEventBody::Domain(DomainEvent::GovernanceVoteCast { .. })
                        ) | (
                            false,
                            2,
                            WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
                        ) | (
                            false,
                            0 | 1 | 3,
                            WorldEventBody::Domain(DomainEvent::GovernanceVoteCast { .. })
                        )
                    ));
                    hot.preflight_domain_event(&body).unwrap();
                    hot.append_action_accepted_event(&front.original).unwrap();
                    let event_index = hot.journal.events.len();
                    let id = hot
                        .append_event(body, Some(CausedBy::Action(front.original.id)))
                        .unwrap();
                    let mut pending = Some(settled);
                    let mut published = frame
                        .dispatch_settled_action(&front, &mut pending, MAX)
                        .unwrap()
                        .unwrap();
                    assert!(pending.is_none());
                    if index == 0 {
                        assert_eq!(hot.state.materials["old-ore"], 8);
                        assert_eq!(
                            hot.state.material_ledgers[&MaterialLedgerId::World]["current-ore"],
                            13
                        );
                        assert!(
                            frame
                                .contribute(|ctx| frame
                                    .materials
                                    .projection(ctx)
                                    .map(|value| value.is_none()))
                                .unwrap()
                        );
                    }
                    assert_eq!(published.result().id, id);
                    assert_eq!(published.result().index, event_index);
                    let stage = frame.commands.stage.as_ref().unwrap();
                    assert_eq!(stage.private_event_count(), hot.journal.events.len());
                    for (index, expected) in hot.journal.events.iter().enumerate() {
                        assert_eq!(
                            stage
                                .clone_private_tick_event(frame.control, index, MAX)
                                .unwrap()
                                .value(),
                            expected
                        );
                    }
                    frame
                        .contribute(|ctx| {
                            let actor = frame.agents.read("actor", ctx)?.unwrap();
                            let mailbox = &hot.state.agents["actor"].mailbox;
                            assert_eq!(actor.mailbox().len(ctx)?, mailbox.len());
                            for (index, expected) in mailbox.iter().enumerate() {
                                assert_eq!(actor.mailbox().get(index, ctx)?, Some(expected));
                            }
                            Ok(())
                        })
                        .unwrap();
                    assert_eq!(
                        frame
                            .run_settled_pre_post_events(
                                &front,
                                &mut published,
                                prefix(),
                                &mut worker,
                                MAX
                            )
                            .unwrap_or_else(|_| panic!("native Gameplay PostEvent")),
                        0
                    );
                    assert_eq!(
                        frame
                            .run_settled_post_action(&front, published, prefix(), &mut worker, MAX)
                            .unwrap_or_else(|_| panic!("native Gameplay PostAction")),
                        0
                    );
                    assert_eq!(
                        &*frame.prefix_state_root(8 << 20).unwrap(),
                        &hot.current_state_root_hash().unwrap()
                    );
                }
            },
        );
    }
}
