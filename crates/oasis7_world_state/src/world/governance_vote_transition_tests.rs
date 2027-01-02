use super::*;
use crate::{
    DomainEvent, GovernanceVoteState, GovernanceVoteWeightSnapshotState, agent_cell::AgentCell,
    agent_state::AgentState,
};
use oasis7_agent_api::world_action::GeoPos;
use std::collections::BTreeMap;

const VOTER: &str = "voter";
const PROPOSAL: &str = "outer-proposal";

fn input(option: &str, weight: u32, now: WorldTime) -> VoteReplayInput<'_> {
    VoteReplayInput {
        voter: VOTER,
        proposal_key: PROPOSAL,
        option,
        weight,
        now,
    }
}

fn proposal() -> GovernanceProposalState {
    GovernanceProposalState {
        proposal_key: "embedded-proposal".into(),
        proposer_agent_id: "proposer".into(),
        title: "proposal".into(),
        description: String::new(),
        options: vec!["yes".into(), "no".into()],
        voting_window_ticks: 10,
        quorum_weight: 1,
        pass_threshold_bps: 5_000,
        opened_at: 2,
        closes_at: 12,
        status: GovernanceProposalStatus::Open,
        finalized_at: None,
        winning_option: None,
        winning_weight: 0,
        total_weight_at_finalize: 0,
        snapshot_at_tick: 2,
        vote_weight_snapshot: BTreeMap::new(),
    }
}

fn world() -> WorldState {
    let mut world = WorldState::default();
    world.agents.insert(
        VOTER.into(),
        AgentCell::new(AgentState::new(VOTER, GeoPos::new(0, 0, 0)), 2),
    );
    world
        .governance_proposals
        .insert(PROPOSAL.into(), proposal());
    world
}

fn event(input: VoteReplayInput<'_>) -> DomainEvent {
    DomainEvent::GovernanceVoteCast {
        voter_agent_id: input.voter.into(),
        proposal_key: input.proposal_key.into(),
        option: input.option.into(),
        weight: input.weight,
    }
}

#[test]
fn replay_replaces_same_and_changed_ballots_without_rekeying_rows() {
    let mut world = world();
    world.governance_votes.insert(
        PROPOSAL.into(),
        GovernanceVoteState {
            proposal_key: "embedded-vote".into(),
            votes_by_agent: BTreeMap::from([(
                VOTER.into(),
                GovernanceVoteBallotState {
                    option: "yes".into(),
                    weight: 8,
                    voted_at: 5,
                },
            )]),
            tallies: BTreeMap::from([("yes".into(), 8), ("no".into(), u64::MAX)]),
            total_weight: 2,
            last_updated_at: 5,
        },
    );
    let first = input("yes", 3, 10);
    let plan = plan_vote_replay(
        &mut HotVoteReplay(crate::AsPublicationWorldView::as_publication_world_view(
            &world,
        )),
        first,
    )
    .unwrap();
    assert_eq!(plan.previous_tally, None);
    assert_eq!(plan.tally, 3);
    assert_eq!(plan.total_weight, 3);
    world.apply_domain_event(&event(first), first.now).unwrap();

    let changed = input("no", 4, 12);
    let plan = plan_vote_replay(
        &mut HotVoteReplay(crate::AsPublicationWorldView::as_publication_world_view(
            &world,
        )),
        changed,
    )
    .unwrap();
    assert_eq!(
        plan.previous_tally,
        Some(VoteTallyChange {
            option: "yes",
            amount: None
        })
    );
    assert_eq!(plan.tally, u64::MAX);
    world
        .apply_domain_event(&event(changed), changed.now)
        .unwrap();
    let votes = &world.governance_votes[PROPOSAL];
    assert_eq!(votes.proposal_key, "embedded-vote");
    assert_eq!(votes.total_weight, 4);
    assert_eq!(votes.tallies, BTreeMap::from([("no".into(), u64::MAX)]));
    assert_eq!(votes.votes_by_agent[VOTER].weight, 4);
    assert_eq!(votes.last_updated_at, 12);
    assert_eq!(world.agents[VOTER].last_active, 12);
}

#[test]
fn original_guard_order_and_embedded_snapshot_fields_are_preserved() {
    let mut world = world();
    let choice = input("yes", 4, 13);
    let stored = world.governance_proposals.get_mut(PROPOSAL).unwrap();
    stored.status = GovernanceProposalStatus::Rejected;
    stored.vote_weight_snapshot.insert(
        "someone-else".into(),
        GovernanceVoteWeightSnapshotState::default(),
    );
    let missing_voter = VoteReplayInput {
        voter: "unknown",
        ..choice
    };
    assert!(matches!(
        world.apply_domain_event(&event(missing_voter), missing_voter.now),
        Err(WorldError::AgentNotFound { agent_id }) if agent_id == "unknown"
    ));
    let missing_proposal = VoteReplayInput {
        proposal_key: "unknown",
        ..choice
    };
    assert!(matches!(
        world.apply_domain_event(&event(missing_proposal), missing_proposal.now),
        Err(WorldError::ResourceBalanceInvalid { reason }) if reason == "governance vote references unknown proposal: unknown"
    ));
    assert!(matches!(
        world.apply_domain_event(&event(choice), choice.now),
        Err(WorldError::ResourceBalanceInvalid { reason }) if reason == "governance proposal is not open: outer-proposal"
    ));

    world.governance_proposals.get_mut(PROPOSAL).unwrap().status = GovernanceProposalStatus::Open;
    assert!(matches!(
        world.apply_domain_event(&event(choice), choice.now),
        Err(WorldError::ResourceBalanceInvalid { reason }) if reason == "governance proposal already closed at 12: outer-proposal"
    ));
    assert!(matches!(
        world.apply_domain_event(&event(choice), 12),
        Err(WorldError::ResourceBalanceInvalid { reason }) if reason == "voter is not in governance snapshot: proposal=embedded-proposal voter=voter"
    ));

    let stored = world.governance_proposals.get_mut(PROPOSAL).unwrap();
    stored.vote_weight_snapshot.insert(
        VOTER.into(),
        GovernanceVoteWeightSnapshotState {
            agent_id: "different-embedded-voter".into(),
            vote_weight_cap: 3,
            ..Default::default()
        },
    );
    assert!(matches!(
        world.apply_domain_event(&event(choice), 12),
        Err(WorldError::ResourceBalanceInvalid { reason }) if reason == "vote weight 4 exceeds snapshot cap 3 for voter voter in proposal embedded-proposal"
    ));
    assert!(world.governance_votes.is_empty());
    assert_eq!(world.agents[VOTER].last_active, 2);
}

struct Metered<'a> {
    hot: HotVoteReplay<'a>,
    old: &'a GovernanceVoteBallotState,
    remaining: u64,
}

impl<'a> VoteReplayRead<'a> for Metered<'a> {
    type Error = &'static str;

    fn charge_work(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error> {
        self.remaining = self
            .remaining
            .checked_sub(visits + bytes)
            .ok_or("work exhausted")?;
        Ok(())
    }

    fn voter_exists(&mut self, voter: &str) -> Result<bool, Self::Error> {
        self.charge_work(1, voter.len() as u64)?;
        self.hot.voter_exists(voter).map_err(|never| match never {})
    }

    fn proposal(&mut self, key: &str) -> Result<Option<&'a GovernanceProposalState>, Self::Error> {
        self.charge_work(1, key.len() as u64)?;
        self.hot.proposal(key).map_err(|never| match never {})
    }

    fn ballot(
        &mut self,
        proposal: &str,
        voter: &str,
    ) -> Result<Option<&'a GovernanceVoteBallotState>, Self::Error> {
        self.charge_work(1, (proposal.len() + voter.len()) as u64)?;
        Ok(Some(self.old))
    }

    fn tally(&mut self, proposal: &str, option: &str) -> Result<Option<u64>, Self::Error> {
        self.charge_work(1, (proposal.len() + option.len()) as u64)?;
        Ok((option == self.old.option).then_some(3))
    }

    fn total_weight(&mut self, proposal: &str) -> Result<u64, Self::Error> {
        self.charge_work(1, proposal.len() as u64)?;
        Ok(3)
    }
}

#[test]
fn latest_view_uses_funded_inputs_and_can_cancel_at_the_final_plan() {
    let world = world();
    let old = GovernanceVoteBallotState {
        option: "yes".into(),
        weight: 3,
        voted_at: 10,
    };
    let read = |remaining| Metered {
        hot: HotVoteReplay(crate::AsPublicationWorldView::as_publication_world_view(
            &world,
        )),
        old: &old,
        remaining,
    };
    let choice = input("no", 0, 12);
    let mut baseline = read(u64::MAX);
    let plan = plan_vote_replay(&mut baseline, choice).unwrap();
    assert_eq!(
        plan.previous_tally,
        Some(VoteTallyChange {
            option: "yes",
            amount: None
        })
    );
    assert_eq!(plan.tally, 0);
    assert_eq!(plan.total_weight, 0);
    let exact = u64::MAX - baseline.remaining;
    assert_eq!(plan_vote_replay(&mut read(exact), choice).unwrap(), plan);
    assert!(matches!(
        plan_vote_replay(&mut read(exact - 1), choice),
        Err(VoteReplayError::Read("work exhausted"))
    ));
    assert!(world.governance_votes.is_empty());
    assert_eq!(world.agents[VOTER].last_active, 2);
}

#[test]
fn proposal_only_projection_preserves_retained_votes_and_rejects_duplicate_outer_keys() {
    use crate::state::{TickGameplayProposals, WorldStateProjection};

    let mut base = world();
    base.governance_votes.insert(
        PROPOSAL.into(),
        GovernanceVoteState {
            proposal_key: "legacy-vote".into(),
            votes_by_agent: BTreeMap::new(),
            tallies: BTreeMap::from([("yes".into(), 9)]),
            total_weight: 9,
            last_updated_at: 4,
        },
    );
    let mut opened = proposal();
    opened.proposal_key = "new-inner".into();
    let mut expected = base.clone();
    expected
        .governance_proposals
        .insert("new-outer".into(), opened.clone());
    let rows = [("new-outer", &opened)];
    let projected =
        WorldStateProjection::borrowed(&base).with_tick_gameplay_proposals(TickGameplayProposals {
            opened: &rows,
            finalized: &[],
        });
    assert_eq!(
        serde_cbor::to_vec(&projected).unwrap(),
        serde_cbor::to_vec(&expected).unwrap()
    );
    let duplicate = [rows[0], rows[0]];
    let projected =
        WorldStateProjection::borrowed(&base).with_tick_gameplay_proposals(TickGameplayProposals {
            opened: &duplicate,
            finalized: &[],
        });
    assert!(serde_cbor::to_vec(&projected).is_err());
}
