//! Latest gameplay voting rows and one detached, paid Tick contribution.
use super::super::{Admitted, Update};
#[cfg(test)]
use super::FrontData;
use super::{
    TickFrame,
    agents::{AgentRows, PreparedBuildActor, pay_lookup},
    build_factory::MapGrowth,
};
use crate::world::{
    effect_event_stage::StageError,
    gameplay_vote_admission::{PaidVoteAdmissionRows, VoteRequest, prepare_vote_admission},
    paged_actions::PagedActionError,
    paid_diagnostic,
};
use crate::{
    Action, ActionEnvelope, DomainEvent, GovernanceProposalState, GovernanceProposalStatus,
    GovernanceVoteBallotState, WorldError, WorldState,
};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation, ReservedValue};
use oasis7_world_state::{
    control_page_cbor::{ControlPageContext, OwnedTickDomainEvent},
    world::governance_vote_transition::{
        VoteReplayError, VoteReplayInput, VoteReplayPlan, VoteReplayRead, plan_vote_replay,
    },
};
use std::{
    collections::{BTreeMap, btree_map::Entry},
    mem::size_of,
};

#[path = "paged_tick_gameplay_vote_root.rs"]
mod root;

type Result<T> = std::result::Result<T, PagedActionError>;

fn invalid() -> PagedActionError {
    PagedActionError::Invalid("tick Gameplay vote capacity or source pool")
}

/// Latest proposal produced by the same private ordinary frame. The later
/// open/finalize stage keeps the graph and supplies a funded borrowed view.
/// A row from a different pool cannot become authorization for a vote.
pub(super) struct GameplayProposalEvidence<'a> {
    pub(super) outer_key: &'a str,
    pub(super) proposal: &'a GovernanceProposalState,
}

struct ProposalVotes {
    ballots: BTreeMap<String, Update<GovernanceVoteBallotState>>,
    tallies: BTreeMap<String, Update<Option<u64>>>,
    total_weight: u64,
    updated_at: u64,
    ballot_nodes: Option<MemoryReservation>,
    tally_nodes: Option<MemoryReservation>,
    _outer_key: MemoryReservation,
}

impl ProposalVotes {
    fn new(key: MemoryReservation) -> Self {
        Self {
            ballots: BTreeMap::new(),
            tallies: BTreeMap::new(),
            total_weight: 0,
            updated_at: 0,
            ballot_nodes: None,
            tally_nodes: None,
            _outer_key: key,
        }
    }
}

pub(super) struct GameplayVoteRows<'a> {
    base: &'a WorldState,
    rows: BTreeMap<String, ProposalVotes>,
    nodes: Option<MemoryReservation>,
    pool: MemoryBudget,
}

impl<'a> GameplayVoteRows<'a> {
    pub(super) fn new(base: &'a WorldState, pool: &MemoryBudget) -> Self {
        Self {
            base,
            rows: BTreeMap::new(),
            nodes: None,
            pool: pool.clone(),
        }
    }

    fn current_tallies<C: FnMut() -> bool>(
        &self,
        proposal_key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(TallyChoice<'_>, u64)> {
        let latest = self.row(proposal_key, ctx)?;
        let retained = &self.base.governance_votes;
        pay_lookup(retained.len(), proposal_key, ctx)?;
        let retained = retained.get(proposal_key);
        let mut choice = TallyChoice::default();
        if let Some(retained) = retained {
            for (option, weight) in &retained.tallies {
                if let Some(latest) = latest {
                    pay_lookup(latest.tallies.len(), option, ctx)?;
                    if latest.tallies.contains_key(option) {
                        continue;
                    }
                }
                ctx.charge_work(2, choice.comparison_bytes(option))?;
                choice.observe(option, *weight);
            }
        }
        if let Some(latest) = latest {
            for (option, value) in &latest.tallies {
                ctx.charge_work(2, choice.comparison_bytes(option))?;
                if let Some(weight) = *update_value(value, ctx)? {
                    choice.observe(option, weight);
                }
            }
        }
        let total = latest.map_or_else(
            || retained.map_or(0, |row| row.total_weight),
            |row| row.total_weight,
        );
        Ok((choice, total))
    }

    pub(super) fn prepare_empty<C: FnMut() -> bool>(
        &self,
        key: &str,
        now: u64,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<PreparedEmptyVote>> {
        if self.row(key, ctx)?.is_some() {
            return Ok(None);
        }
        let base = &self.base.governance_votes;
        pay_lookup(base.len(), key, ctx)?;
        if base.contains_key(key) {
            return Ok(None);
        }
        self.prepare_vote_row(key, now, 0, ctx).map(Some)
    }

    pub(super) fn prepare_finalization<C: FnMut() -> bool>(
        &self,
        key: &str,
        now: u64,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<PreparedVoteFinalization>> {
        if self.row(key, ctx)?.is_some() {
            pay_lookup(self.rows.len(), key, ctx)?;
            return Ok(Some(PreparedVoteFinalization::Latest));
        }
        let base = &self.base.governance_votes;
        pay_lookup(base.len(), key, ctx)?;
        let Some(row) = base.get(key) else {
            return Ok(None);
        };
        Ok(Some(PreparedVoteFinalization::Retained(
            self.prepare_vote_row(key, now, row.total_weight, ctx)?,
        )))
    }

    fn prepare_vote_row<C: FnMut() -> bool>(
        &self,
        key: &str,
        now: u64,
        total_weight: u64,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedEmptyVote> {
        let count = self.rows.len().checked_add(1).ok_or_else(invalid)?;
        pay_lookup(count, key, ctx)?;
        let growth =
            MapGrowth::prepare::<String, ProposalVotes, _>(count, self.nodes.as_ref(), ctx)?;
        ctx.charge_work(1, key.len() as u64)?;
        let fee = ctx
            .memory_budget()
            .reserve(key.len(), MemoryClass::Ordinary)?;
        let mut row = ProposalVotes::new(fee);
        row.updated_at = now;
        row.total_weight = total_weight;
        Ok(PreparedEmptyVote {
            key: key.to_owned(),
            row,
            growth,
        })
    }

    fn row<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&ProposalVotes>> {
        ctx.qualify_owned_control_allocations()?;
        if !self.pool.same_pool(ctx.memory_budget())
            || self
                .nodes
                .as_ref()
                .is_some_and(|fee| !fee.uses_budget(ctx.memory_budget()))
        {
            return Err(invalid());
        }
        pay_lookup(self.rows.len(), key, ctx)?;
        let row = self.rows.get(key);
        if row.is_some_and(|row| !row._outer_key.uses_budget(ctx.memory_budget())) {
            return Err(invalid());
        }
        Ok(row)
    }

    fn prepare<C: FnMut() -> bool>(
        &self,
        input: VoteReplayInput<'_>,
        plan: VoteReplayPlan<'_>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedGameplayVote> {
        let previous_row = self.row(input.proposal_key, ctx)?;
        let outer_count = self
            .rows
            .len()
            .checked_add(usize::from(previous_row.is_none()))
            .ok_or_else(invalid)?;
        pay_lookup(outer_count, input.proposal_key, ctx)?;
        ctx.charge_work(1, input.proposal_key.len() as u64)?;
        let outer_fee = ctx
            .memory_budget()
            .reserve(input.proposal_key.len(), MemoryClass::Ordinary)?;
        let outer_growth =
            MapGrowth::prepare::<String, ProposalVotes, _>(outer_count, self.nodes.as_ref(), ctx)?;
        let ballot_count = previous_row.map_or(0, |row| row.ballots.len());
        let add_ballot = match previous_row {
            Some(row) => {
                pay_lookup(ballot_count, input.voter, ctx)?;
                !row.ballots.contains_key(input.voter)
            }
            None => true,
        };
        let ballot_count = ballot_count
            .checked_add(usize::from(add_ballot))
            .ok_or_else(invalid)?;
        let ballot_growth = MapGrowth::prepare::<String, Update<GovernanceVoteBallotState>, _>(
            ballot_count,
            previous_row.and_then(|row| row.ballot_nodes.as_ref()),
            ctx,
        )?;
        pay_lookup(ballot_count, input.voter, ctx)?;
        pay_lookup(ballot_count, input.voter, ctx)?;
        ctx.charge_work(1, plan.option.len() as u64)?;
        let ballot_fee = ctx
            .memory_budget()
            .reserve(plan.option.len(), MemoryClass::Ordinary)?;
        let ballot = Update::new(
            input.voter,
            Admitted::new(
                GovernanceVoteBallotState {
                    option: plan.option.into(),
                    weight: plan.weight,
                    voted_at: plan.updated_at,
                },
                ballot_fee,
            ),
            ctx,
        )?;

        let mut tally_count = previous_row.map_or(0, |row| row.tallies.len());
        for option in [
            Some(plan.option),
            plan.previous_tally.map(|change| change.option),
        ]
        .into_iter()
        .flatten()
        {
            pay_lookup(tally_count, option, ctx)?;
            let new_key = previous_row.is_none_or(|row| !row.tallies.contains_key(option));
            tally_count = tally_count
                .checked_add(usize::from(new_key))
                .ok_or_else(invalid)?;
        }
        let tally_growth = MapGrowth::prepare::<String, Update<Option<u64>>, _>(
            tally_count,
            previous_row.and_then(|row| row.tally_nodes.as_ref()),
            ctx,
        )?;
        let mut tally = |option: &str, amount| {
            pay_lookup(tally_count, option, ctx)?;
            pay_lookup(tally_count, option, ctx)?;
            let fee = ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?;
            Update::new(option, Admitted::new(amount, fee), ctx)
        };
        let next_tally = tally(plan.option, Some(plan.tally))?;
        let old_tally = plan
            .previous_tally
            .map(|change| tally(change.option, change.amount))
            .transpose()?;

        Ok(PreparedGameplayVote {
            proposal_key: input.proposal_key.to_owned(),
            ballot,
            next_tally,
            old_tally,
            total_weight: plan.total_weight,
            updated_at: plan.updated_at,
            ballot_growth,
            tally_growth,
            outer_growth,
            outer_fee,
        })
    }
}

pub(super) struct PreparedEmptyVote {
    key: String,
    row: ProposalVotes,
    growth: MapGrowth,
}

impl PreparedEmptyVote {
    pub(super) fn apply(self, votes: &mut GameplayVoteRows<'_>) {
        self.growth.apply(&mut votes.nodes);
        let prior = votes.rows.insert(self.key, self.row);
        debug_assert!(prior.is_none());
    }
}

pub(super) enum PreparedVoteFinalization {
    Latest,
    Retained(PreparedEmptyVote),
}

impl PreparedVoteFinalization {
    pub(super) fn apply(self, key: &str, now: u64, latest: &mut GameplayVoteRows<'_>) {
        match self {
            Self::Latest => {
                latest
                    .rows
                    .get_mut(key)
                    .expect("prepared gameplay votes")
                    .updated_at = now;
            }
            Self::Retained(row) => row.apply(latest),
        }
    }
}

struct PreparedGameplayVote {
    proposal_key: String,
    ballot: Update<GovernanceVoteBallotState>,
    next_tally: Update<Option<u64>>,
    old_tally: Option<Update<Option<u64>>>,
    total_weight: u64,
    updated_at: u64,
    ballot_growth: MapGrowth,
    tally_growth: MapGrowth,
    outer_growth: MapGrowth,
    outer_fee: MemoryReservation,
}

impl PreparedGameplayVote {
    fn apply(self, latest: &mut GameplayVoteRows<'_>) {
        fn replace<V>(rows: &mut BTreeMap<String, Update<V>>, mut update: Update<V>) {
            drop(rows.remove_entry(&update.key));
            let key = std::mem::take(&mut update.key);
            rows.insert(key, update);
        }

        self.outer_growth.apply(&mut latest.nodes);
        let current = match latest.rows.entry(self.proposal_key) {
            Entry::Vacant(entry) => entry.insert(ProposalVotes::new(self.outer_fee)),
            Entry::Occupied(entry) => {
                drop(self.outer_fee);
                entry.into_mut()
            }
        };
        self.ballot_growth.apply(&mut current.ballot_nodes);
        self.tally_growth.apply(&mut current.tally_nodes);
        replace(&mut current.ballots, self.ballot);
        if let Some(old) = self.old_tally {
            replace(&mut current.tallies, old);
        }
        replace(&mut current.tallies, self.next_tally);
        current.total_weight = self.total_weight;
        current.updated_at = self.updated_at;
    }
}

struct VoteRead<'row, 'world> {
    agents: &'row AgentRows<'world>,
    votes: &'row GameplayVoteRows<'world>,
    proposals: &'row super::gameplay_proposal::GameplayProposalRows<'world>,
    proposal: Option<&'row ReservedValue<GameplayProposalEvidence<'row>>>,
}

impl<'row> PaidVoteAdmissionRows<'row> for VoteRead<'row, '_> {
    fn has_voter<C: FnMut() -> bool>(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool> {
        self.agents.build_actor_exists(id, ctx)
    }

    fn proposal<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&'row GovernanceProposalState>> {
        if self.proposals.is_finalized(key, ctx)? {
            return Err(invalid());
        }
        if let Some(hint) = self.proposal {
            ctx.charge_work(
                1,
                (hint.outer_key.len() as u64).saturating_add(key.len() as u64),
            )?;
            if !hint.uses_budget(ctx.memory_budget()) {
                return Err(invalid());
            }
            if hint.outer_key == key {
                let candidate = self.proposals.latest_candidate(key, ctx)?;
                return Ok(candidate.or(Some(hint.proposal)));
            }
        }
        self.proposals.latest(key, ctx)
    }
}

struct ReplayRead<'row, 'world, 'c, 'ctx, C> {
    latest: &'row VoteRead<'row, 'world>,
    ctx: &'c mut ControlPageContext<'ctx, C>,
}

fn update_value<'a, V, C: FnMut() -> bool>(
    update: &'a Update<V>,
    ctx: &ControlPageContext<'_, C>,
) -> Result<&'a V> {
    if !update.fee.uses_budget(ctx.memory_budget())
        || !update._key_fee.uses_budget(ctx.memory_budget())
    {
        return Err(invalid());
    }
    Ok(&update.value)
}

impl<'row, C: FnMut() -> bool> VoteReplayRead<'row> for ReplayRead<'row, '_, '_, '_, C> {
    type Error = PagedActionError;

    fn charge_work(&mut self, visits: u64, bytes: u64) -> Result<()> {
        self.ctx.charge_work(visits, bytes)?;
        Ok(())
    }

    fn voter_exists(&mut self, voter: &str) -> Result<bool> {
        self.latest.has_voter(voter, self.ctx)
    }

    fn proposal(&mut self, key: &str) -> Result<Option<&'row GovernanceProposalState>> {
        self.latest.proposal(key, self.ctx)
    }

    fn ballot(
        &mut self,
        proposal: &str,
        voter: &str,
    ) -> Result<Option<&'row GovernanceVoteBallotState>> {
        if let Some(latest) = self.latest.votes.row(proposal, self.ctx)? {
            pay_lookup(latest.ballots.len(), voter, self.ctx)?;
            if let Some(value) = latest.ballots.get(voter) {
                return Ok(Some(update_value(value, self.ctx)?));
            }
        }
        let base = &self.latest.votes.base.governance_votes;
        pay_lookup(base.len(), proposal, self.ctx)?;
        let Some(row) = base.get(proposal) else {
            return Ok(None);
        };
        pay_lookup(row.votes_by_agent.len(), voter, self.ctx)?;
        Ok(row.votes_by_agent.get(voter))
    }

    fn tally(&mut self, proposal: &str, option: &str) -> Result<Option<u64>> {
        if let Some(latest) = self.latest.votes.row(proposal, self.ctx)? {
            pay_lookup(latest.tallies.len(), option, self.ctx)?;
            if let Some(update) = latest.tallies.get(option) {
                return Ok(*update_value(update, self.ctx)?);
            }
        }
        let base = &self.latest.votes.base.governance_votes;
        pay_lookup(base.len(), proposal, self.ctx)?;
        let Some(row) = base.get(proposal) else {
            return Ok(None);
        };
        pay_lookup(row.tallies.len(), option, self.ctx)?;
        Ok(row.tallies.get(option).copied())
    }

    fn total_weight(&mut self, proposal: &str) -> Result<u64> {
        self.ctx.charge_work(1, size_of::<u64>() as u64)?;
        if let Some(latest) = self.latest.votes.row(proposal, self.ctx)? {
            return Ok(latest.total_weight);
        }
        let base = &self.latest.votes.base.governance_votes;
        pay_lookup(base.len(), proposal, self.ctx)?;
        Ok(base.get(proposal).map_or(0, |row| row.total_weight))
    }
}

impl<'frame, R, W, C> TickFrame<'frame, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    // dark: #8600 supplies this exact native event to the governance tail.
    pub(super) fn prepare_gameplay_finalization(
        &self,
        proposal_key: &str,
        maximum: usize,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        self.contribute(|ctx| {
            let Some(proposal) = self.gameplay_proposals.latest(proposal_key, ctx)? else {
                return Ok(None);
            };
            ctx.charge_work(2, 0)?;
            if proposal.status != GovernanceProposalStatus::Open
                || proposal.closes_at > self.clock.time()
                || self.gameplay_proposals.is_finalized(proposal_key,ctx)?
            {
                return Ok(None);
            }
            let (choice, total_weight) = self.gameplay_votes.current_tallies(proposal_key, ctx)?;
            ctx.charge_work(4, 0)?;
            let (winning_option, winning_weight, passed) = choice.finish(proposal, total_weight);
            Ok(Some(ctx.construct_tick_domain_event_body(
                oasis7_world_state::control_page_cbor::DomainEventParts::GovernanceProposalFinalized {
                    proposal_key,
                    winning_option,
                    winning_weight,
                    total_weight,
                    passed,
                },
                maximum,
            )?))
        })
    }

    pub(super) fn prepare_gameplay_vote(
        &self,
        selected: &ActionEnvelope,
        maximum: usize,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        let latest = self.vote_read(None);
        self.contribute(|ctx| admit_vote(&latest, selected, self.clock.time(), maximum, ctx))
    }

    pub(super) fn prepare_gameplay_vote_writes(
        &self,
        event: &OwnedTickDomainEvent,
        maximum: usize,
    ) -> Result<Option<PreparedVoteWrites>> {
        let latest = self.vote_read(None);
        self.contribute(|ctx| prepare_vote_writes(&latest, event, self.clock.time(), maximum, ctx))
    }

    fn vote_read<'row>(
        &'row self,
        proposal: Option<&'row ReservedValue<GameplayProposalEvidence<'row>>>,
    ) -> VoteRead<'row, 'frame> {
        VoteRead {
            agents: &self.agents,
            votes: &self.gameplay_votes,
            proposals: &self.gameplay_proposals,
            proposal,
        }
    }

    #[cfg(test)]
    pub(super) fn contribute_gameplay_vote(
        &mut self,
        front: &FrontData,
        proposal: Option<ReservedValue<GameplayProposalEvidence<'_>>>,
        maximum: usize,
        admit: impl FnOnce(&OwnedTickDomainEvent, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        let now = self.clock.time();
        let latest = self.vote_read(proposal.as_ref());
        let staged = self.contribute(|ctx| {
            if !front.original.uses_budget(ctx.memory_budget()) {
                return Err(invalid());
            }
            let Some(event) = admit_vote(&latest, &front.original, now, maximum, ctx)? else {
                return Ok(None);
            };
            let writes = prepare_vote_writes(&latest, &event, now, maximum, ctx)?;
            Ok(admit(&event, ctx)?.then_some((event, writes)))
        })?;
        let Some((event, writes)) = staged else {
            return Ok(None);
        };
        if let Some(writes) = writes {
            writes.apply(&mut self.gameplay_votes, &mut self.agents);
        }
        Ok(Some(event))
    }
}

fn admit_vote<C: FnMut() -> bool>(
    latest: &VoteRead<'_, '_>,
    selected: &ActionEnvelope,
    now: u64,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<OwnedTickDomainEvent>> {
    ctx.charge_work(1, size_of::<ActionEnvelope>() as u64)?;
    let Action::CastGovernanceVote {
        voter_agent_id,
        proposal_key,
        option,
        weight,
    } = &selected.action
    else {
        return Ok(None);
    };
    let request = VoteRequest {
        action_id: selected.id,
        voter: voter_agent_id,
        proposal_key,
        option,
        weight: *weight,
    };
    prepare_vote_admission(latest, request, now, maximum, ctx).map(Some)
}

pub(super) struct PreparedVoteWrites {
    votes: PreparedGameplayVote,
    activity: PreparedBuildActor,
}

impl PreparedVoteWrites {
    pub(super) fn apply(self, votes: &mut GameplayVoteRows<'_>, agents: &mut AgentRows<'_>) {
        self.votes.apply(votes);
        self.activity.apply(agents);
    }
}

fn prepare_vote_writes<C: FnMut() -> bool>(
    latest: &VoteRead<'_, '_>,
    event: &OwnedTickDomainEvent,
    now: u64,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<PreparedVoteWrites>> {
    let input = match event.value() {
        DomainEvent::GovernanceVoteCast {
            voter_agent_id,
            proposal_key,
            option,
            weight,
        } => VoteReplayInput {
            voter: voter_agent_id,
            proposal_key,
            option,
            weight: *weight,
            now,
        },
        DomainEvent::ActionRejected { .. } => return Ok(None),
        _ => return Err(PagedActionError::Invalid("tick Gameplay vote outcome")),
    };
    let plan = match plan_vote_replay(&mut ReplayRead { latest, ctx }, input) {
        Ok(plan) => plan,
        Err(VoteReplayError::Read(error)) => return Err(error),
        Err(VoteReplayError::Rejected(reason)) => {
            let (reason, fee) = paid_diagnostic::prepare(
                format_args!("{reason}"),
                size_of::<WorldError>(),
                maximum,
                "tick Gameplay vote replay diagnostic",
                ctx,
            )?;
            return Err(StageError::PaidWorld {
                error: WorldError::ResourceBalanceInvalid { reason },
                _fee: fee,
            }
            .into());
        }
    };
    let votes = latest.votes.prepare(input, plan, ctx)?;
    let activity = latest
        .agents
        .prepare_build_actor(input.voter, None, now, ctx)?;
    Ok(Some(PreparedVoteWrites { votes, activity }))
}

// dark: #8600 selects a winner across borrowed retained and staged rows.
#[derive(Default)]
struct TallyChoice<'a>(Option<(&'a str, u64)>);

impl<'a> TallyChoice<'a> {
    fn observe(&mut self, option: &'a str, weight: u64) {
        if self.0.is_none_or(|(previous, highest)| {
            weight > highest || (weight == highest && option < previous)
        }) {
            self.0 = Some((option, weight));
        }
    }

    fn comparison_bytes(&self, option: &str) -> u64 {
        let compared = option
            .len()
            .min(self.0.map_or(0, |(current, _)| current.len()));
        (compared as u64).saturating_mul(2)
    }

    fn finish(
        self,
        proposal: &GovernanceProposalState,
        total_weight: u64,
    ) -> (Option<&'a str>, u64, bool) {
        let winner = self
            .0
            .map_or((None, 0), |(option, weight)| (Some(option), weight));
        let passed = winner.0.is_some()
            && total_weight >= proposal.quorum_weight
            && total_weight != 0
            && u128::from(winner.1) * 10_000
                >= u128::from(total_weight) * u128::from(proposal.pass_threshold_bps);
        (winner.0, winner.1, passed)
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_tick_gameplay_votes_tests.rs"]
mod tests;
