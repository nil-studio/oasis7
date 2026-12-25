//! Borrowed planning for the original text-keyed gameplay vote reducer.
use crate::{
    GovernanceIdentityStatus, GovernanceProposalState, GovernanceProposalStatus,
    GovernanceVoteBallotState, WorldError, WorldState, WorldTime,
};
use std::{convert::Infallible, fmt, mem::size_of};

#[derive(Clone, Copy)]
pub struct VoteReplayInput<'a> {
    pub voter: &'a str,
    pub proposal_key: &'a str,
    pub option: &'a str,
    pub weight: u32,
    pub now: WorldTime,
}

/// A read view supplies actual latest rows and charges each lookup. The plan
/// borrows ballot text and does not reserve, allocate, or mutate any row.
pub trait VoteReplayRead<'a> {
    type Error;

    fn charge_work(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error>;
    fn voter_exists(&mut self, voter: &str) -> Result<bool, Self::Error>;
    fn proposal(&mut self, key: &str) -> Result<Option<&'a GovernanceProposalState>, Self::Error>;
    fn ballot(
        &mut self,
        proposal: &str,
        voter: &str,
    ) -> Result<Option<&'a GovernanceVoteBallotState>, Self::Error>;
    fn tally(&mut self, proposal: &str, option: &str) -> Result<Option<u64>, Self::Error>;
    fn total_weight(&mut self, proposal: &str) -> Result<u64, Self::Error>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoteTallyChange<'a> {
    pub option: &'a str,
    /// The old tally is removed when its post-deduction value is zero.
    pub amount: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoteReplayPlan<'a> {
    pub previous_tally: Option<VoteTallyChange<'a>>,
    pub option: &'a str,
    pub weight: u32,
    /// The voted-for option is always written, including a legacy zero vote.
    pub tally: u64,
    pub total_weight: u64,
    pub updated_at: WorldTime,
}

#[derive(Debug)]
pub enum VoteReplayError<'a, E> {
    Read(E),
    Rejected(VoteRejection<'a>),
}

#[derive(Debug)]
pub struct VoteRejection<'a>(Rejection<'a>);

#[derive(Debug)]
enum Rejection<'a> {
    MissingVoter(&'a str),
    MissingProposal(&'a str),
    ProposalNotOpen(&'a str),
    ProposalClosed {
        key: &'a str,
        closes_at: WorldTime,
    },
    MissingSnapshot {
        key: &'a str,
        voter: &'a str,
    },
    InactiveSnapshot {
        key: &'a str,
        voter: &'a str,
        status: GovernanceIdentityStatus,
    },
    ZeroCap {
        key: &'a str,
        voter: &'a str,
    },
    AboveCap {
        key: &'a str,
        voter: &'a str,
        requested: u32,
        limit: u32,
    },
}

impl VoteRejection<'_> {
    pub(crate) fn into_world_error(self) -> WorldError {
        match self.0 {
            Rejection::MissingVoter(voter) => WorldError::AgentNotFound {
                agent_id: voter.into(),
            },
            _ => WorldError::ResourceBalanceInvalid {
                reason: self.to_string(),
            },
        }
    }
}

impl fmt::Display for VoteRejection<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Rejection::MissingVoter(voter) => write!(formatter, "agent not found: {voter}"),
            Rejection::MissingProposal(key) => write!(
                formatter,
                "governance vote references unknown proposal: {key}"
            ),
            Rejection::ProposalNotOpen(key) => {
                write!(formatter, "governance proposal is not open: {key}")
            }
            Rejection::ProposalClosed { key, closes_at } => write!(
                formatter,
                "governance proposal already closed at {closes_at}: {key}"
            ),
            Rejection::MissingSnapshot { key, voter } => write!(
                formatter,
                "voter is not in governance snapshot: proposal={key} voter={voter}"
            ),
            Rejection::InactiveSnapshot { key, voter, status } => write!(
                formatter,
                "governance identity is not active: proposal={key} voter={voter} status={status:?}"
            ),
            Rejection::ZeroCap { key, voter } => write!(
                formatter,
                "governance vote weight cap is zero: proposal={key} voter={voter}"
            ),
            Rejection::AboveCap {
                key,
                voter,
                requested,
                limit,
            } => write!(
                formatter,
                "vote weight {requested} exceeds snapshot cap {limit} for voter {voter} in proposal {key}"
            ),
        }
    }
}

impl<'a, E> From<Rejection<'a>> for VoteReplayError<'a, E> {
    fn from(reason: Rejection<'a>) -> Self {
        Self::Rejected(VoteRejection(reason))
    }
}

impl VoteReplayError<'_, Infallible> {
    pub(crate) fn into_world_error(self) -> WorldError {
        match self {
            Self::Rejected(error) => error.into_world_error(),
            Self::Read(never) => match never {},
        }
    }
}

/// Effective weight is bound to the proposal's original identity snapshot.
/// Admission and replay share this decision and its original diagnostics.
pub fn vote_weight<'a, E>(
    proposal: &'a GovernanceProposalState,
    voter: &'a str,
    requested: u32,
    mut work: impl FnMut(u64, u64) -> Result<(), E>,
) -> Result<u32, VoteReplayError<'a, E>> {
    work(1, size_of::<u32>() as u64).map_err(VoteReplayError::Read)?;
    let snapshot = &proposal.vote_weight_snapshot;
    if snapshot.is_empty() {
        return Ok(requested);
    }
    let depth = (usize::BITS - snapshot.len().leading_zeros()) as u64;
    let probes = 12 * depth;
    let bytes = probes.saturating_mul((voter.len() as u64).saturating_add(1));
    work(
        probes + 1,
        bytes.saturating_add((size_of::<u32>() * 2) as u64),
    )
    .map_err(VoteReplayError::Read)?;

    // Vote selection looks up the outer key. Snapshot diagnostics identify the
    // actual proposal value, even if a legacy row has a differing inner key.
    let key = proposal.proposal_key.as_str();
    let Some(identity) = snapshot.get(voter) else {
        return Err(Rejection::MissingSnapshot { key, voter }.into());
    };
    if identity.status != GovernanceIdentityStatus::Active {
        return Err(Rejection::InactiveSnapshot {
            key,
            voter,
            status: identity.status,
        }
        .into());
    }
    if identity.vote_weight_cap == 0 {
        return Err(Rejection::ZeroCap { key, voter }.into());
    }
    if requested > identity.vote_weight_cap {
        return Err(Rejection::AboveCap {
            key,
            voter,
            requested,
            limit: identity.vote_weight_cap,
        }
        .into());
    }
    Ok(requested)
}

pub fn plan_vote_replay<'a, R: VoteReplayRead<'a>>(
    read: &mut R,
    input: VoteReplayInput<'a>,
) -> Result<VoteReplayPlan<'a>, VoteReplayError<'a, R::Error>> {
    use VoteReplayError::Read;

    read.charge_work(1, size_of::<VoteReplayInput<'_>>() as u64)
        .map_err(Read)?;
    if !read.voter_exists(input.voter).map_err(Read)? {
        return Err(Rejection::MissingVoter(input.voter).into());
    }
    let Some(proposal) = read.proposal(input.proposal_key).map_err(Read)? else {
        return Err(Rejection::MissingProposal(input.proposal_key).into());
    };
    read.charge_work(1, (size_of::<WorldTime>() * 2) as u64)
        .map_err(Read)?;
    if proposal.status != GovernanceProposalStatus::Open {
        return Err(Rejection::ProposalNotOpen(input.proposal_key).into());
    }
    if input.now > proposal.closes_at {
        return Err(Rejection::ProposalClosed {
            key: input.proposal_key,
            closes_at: proposal.closes_at,
        }
        .into());
    }
    let effective = vote_weight(proposal, input.voter, input.weight, |visits, bytes| {
        read.charge_work(visits, bytes)
    })?;

    let mut total = read.total_weight(input.proposal_key).map_err(Read)?;
    let mut previous_tally = None;
    let mut target_after_deduction = None;
    if let Some(old) = read.ballot(input.proposal_key, input.voter).map_err(Read)? {
        total = total.saturating_sub(u64::from(old.weight));
        read.charge_work(
            1,
            (old.option.len() as u64).saturating_add(input.option.len() as u64),
        )
        .map_err(Read)?;
        let old_tally = read.tally(input.proposal_key, &old.option).map_err(Read)?;
        let amount = old_tally.map(|tally| tally.saturating_sub(u64::from(old.weight)));
        if old.option == input.option {
            target_after_deduction = Some(amount.unwrap_or(0));
        } else if let Some(amount) = amount {
            previous_tally = Some(VoteTallyChange {
                option: &old.option,
                amount: (amount != 0).then_some(amount),
            });
        }
    }

    let target = match target_after_deduction {
        Some(amount) => amount,
        None => read
            .tally(input.proposal_key, input.option)
            .map_err(Read)?
            .unwrap_or(0),
    };
    let added = u64::from(effective);
    read.charge_work(1, size_of::<VoteReplayPlan<'_>>() as u64)
        .map_err(Read)?;
    Ok(VoteReplayPlan {
        previous_tally,
        option: input.option,
        weight: effective,
        tally: target.saturating_add(added),
        total_weight: total.saturating_add(added),
        updated_at: input.now,
    })
}

pub(super) struct HotVoteReplay<'a>(pub &'a WorldState);

impl<'a> VoteReplayRead<'a> for HotVoteReplay<'a> {
    type Error = Infallible;

    fn charge_work(&mut self, _: u64, _: u64) -> Result<(), Self::Error> {
        Ok(())
    }

    fn voter_exists(&mut self, voter: &str) -> Result<bool, Self::Error> {
        Ok(self.0.agents.contains_key(voter))
    }

    fn proposal(&mut self, key: &str) -> Result<Option<&'a GovernanceProposalState>, Self::Error> {
        Ok(self.0.governance_proposals.get(key))
    }

    fn ballot(
        &mut self,
        proposal: &str,
        voter: &str,
    ) -> Result<Option<&'a GovernanceVoteBallotState>, Self::Error> {
        Ok(self
            .0
            .governance_votes
            .get(proposal)
            .and_then(|row| row.votes_by_agent.get(voter)))
    }

    fn tally(&mut self, proposal: &str, option: &str) -> Result<Option<u64>, Self::Error> {
        Ok(self
            .0
            .governance_votes
            .get(proposal)
            .and_then(|row| row.tallies.get(option))
            .copied())
    }

    fn total_weight(&mut self, proposal: &str) -> Result<u64, Self::Error> {
        Ok(self
            .0
            .governance_votes
            .get(proposal)
            .map_or(0, |row| row.total_weight))
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "governance_vote_transition_tests.rs"]
mod tests;
