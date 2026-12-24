//! Shared original CastGovernanceVote action admission.
use crate::World;
use crate::world::{paged_actions::PagedActionError, paid_diagnostic};
use crate::{
    ActionId, DomainEvent, GovernanceProposalState, GovernanceProposalStatus, RejectReason,
    WorldState, WorldTime,
};
use oasis7_world_state::{
    control_page_cbor::{
        ControlPageContext, DomainEventParts, OwnedTickDomainEvent, RejectReasonParts, TickTextList,
    },
    world::governance_vote_transition::{VoteRejection, VoteReplayError, vote_weight},
};
use std::{convert::Infallible, fmt};

const GOVERNANCE_MAX_VOTE_WEIGHT: u32 = 100;

#[derive(Clone, Copy)]
pub(crate) struct VoteRequest<'a> {
    pub action_id: ActionId,
    pub voter: &'a str,
    pub proposal_key: &'a str,
    pub option: &'a str,
    pub weight: u32,
}

pub(crate) trait VoteAdmissionRead<'a> {
    type Error;

    fn work(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error>;
    fn has_voter(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn proposal(&mut self, key: &str) -> Result<Option<&'a GovernanceProposalState>, Self::Error>;
}

enum Denied<'a> {
    MissingVoter(&'a str),
    EmptyProposal,
    MissingProposal(&'a str),
    ClosedProposal(&'a str),
    ProposalExpired(WorldTime),
    EmptyOption,
    OptionUnavailable { option: &'a str, key: &'a str },
    ZeroWeight,
    WeightTooLarge,
    Snapshot(VoteRejection<'a>),
}

impl fmt::Display for Denied<'_> {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingVoter(id) => write!(output, "agent not found: {id}"),
            Self::EmptyProposal => output.write_str("proposal_key cannot be empty"),
            Self::MissingProposal(key) => write!(output, "governance proposal not found: {key}"),
            Self::ClosedProposal(key) => write!(output, "governance proposal is not open: {key}"),
            Self::ProposalExpired(closes_at) => {
                write!(output, "governance proposal has closed at {closes_at}")
            }
            Self::EmptyOption => output.write_str("vote option cannot be empty"),
            Self::OptionUnavailable { option, key } => write!(
                output,
                "vote option '{option}' is not allowed for proposal {key}"
            ),
            Self::ZeroWeight => output.write_str("vote weight must be > 0"),
            Self::WeightTooLarge => write!(
                output,
                "vote weight must be <= {GOVERNANCE_MAX_VOTE_WEIGHT}"
            ),
            Self::Snapshot(error) => fmt::Display::fmt(error, output),
        }
    }
}

type Decision<'a> = Result<VoteRequest<'a>, Denied<'a>>;

fn admit<'a, R: VoteAdmissionRead<'a>>(
    request: VoteRequest<'a>,
    now: WorldTime,
    read: &mut R,
) -> Result<Decision<'a>, R::Error> {
    if !read.has_voter(request.voter)? {
        return Ok(Err(Denied::MissingVoter(request.voter)));
    }
    read.work(1, request.proposal_key.len() as u64)?;
    let key = request.proposal_key.trim();
    if key.is_empty() {
        return Ok(Err(Denied::EmptyProposal));
    }
    let Some(proposal) = read.proposal(key)? else {
        return Ok(Err(Denied::MissingProposal(key)));
    };
    read.work(1, (std::mem::size_of::<WorldTime>() * 2) as u64)?;
    if proposal.status != GovernanceProposalStatus::Open {
        return Ok(Err(Denied::ClosedProposal(key)));
    }
    if now > proposal.closes_at {
        return Ok(Err(Denied::ProposalExpired(proposal.closes_at)));
    }
    read.work(1, request.option.len() as u64)?;
    let option = request.option.trim();
    if option.is_empty() {
        return Ok(Err(Denied::EmptyOption));
    }

    let mut allowed = false;
    for candidate in &proposal.options {
        read.work(
            1,
            (candidate.len() as u64).saturating_add(option.len() as u64),
        )?;
        if candidate == option {
            allowed = true;
            break;
        }
    }
    if !allowed {
        return Ok(Err(Denied::OptionUnavailable { option, key }));
    }
    if request.weight == 0 {
        return Ok(Err(Denied::ZeroWeight));
    }
    if request.weight > GOVERNANCE_MAX_VOTE_WEIGHT {
        return Ok(Err(Denied::WeightTooLarge));
    }
    match vote_weight(proposal, request.voter, request.weight, |visits, bytes| {
        read.work(visits, bytes)
    }) {
        Ok(_) => Ok(Ok(VoteRequest {
            proposal_key: key,
            option,
            ..request
        })),
        Err(VoteReplayError::Rejected(reason)) => Ok(Err(Denied::Snapshot(reason))),
        Err(VoteReplayError::Read(error)) => Err(error),
    }
}

struct Hot<'a>(&'a WorldState);

impl<'a> VoteAdmissionRead<'a> for Hot<'a> {
    type Error = Infallible;

    fn work(&mut self, _: u64, _: u64) -> Result<(), Infallible> {
        Ok(())
    }

    fn has_voter(&mut self, id: &str) -> Result<bool, Infallible> {
        Ok(self.0.agents.contains_key(id))
    }

    fn proposal(&mut self, key: &str) -> Result<Option<&'a GovernanceProposalState>, Infallible> {
        Ok(self.0.governance_proposals.get(key))
    }
}

pub(crate) fn vote_admission_hot(world: &World, request: VoteRequest<'_>) -> DomainEvent {
    let chosen = admit(request, world.state.time, &mut Hot(&world.state))
        .unwrap_or_else(|never| match never {});
    match chosen {
        Ok(accepted) => DomainEvent::GovernanceVoteCast {
            voter_agent_id: accepted.voter.into(),
            proposal_key: accepted.proposal_key.into(),
            option: accepted.option.into(),
            weight: accepted.weight,
        },
        Err(denied) => DomainEvent::ActionRejected {
            action_id: request.action_id,
            reason: match denied {
                Denied::MissingVoter(agent_id) => RejectReason::AgentNotFound {
                    agent_id: agent_id.into(),
                },
                other => RejectReason::RuleDenied {
                    notes: vec![other.to_string()],
                },
            },
        },
    }
}

pub(crate) trait PaidVoteAdmissionRows<'a> {
    fn has_voter<C: FnMut() -> bool>(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool, PagedActionError>;
    fn proposal<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&'a GovernanceProposalState>, PagedActionError>;
}

struct Paid<'r, 'c, 'ctx, R, C> {
    rows: &'r R,
    ctx: &'c mut ControlPageContext<'ctx, C>,
}

impl<'a, R: PaidVoteAdmissionRows<'a>, C: FnMut() -> bool> VoteAdmissionRead<'a>
    for Paid<'_, '_, '_, R, C>
{
    type Error = PagedActionError;

    fn work(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error> {
        self.ctx.charge_work(visits, bytes)?;
        Ok(())
    }

    fn has_voter(&mut self, id: &str) -> Result<bool, Self::Error> {
        self.rows.has_voter(id, self.ctx)
    }

    fn proposal(&mut self, key: &str) -> Result<Option<&'a GovernanceProposalState>, Self::Error> {
        self.rows.proposal(key, self.ctx)
    }
}

pub(crate) fn prepare_vote_admission<'a, C: FnMut() -> bool>(
    rows: &impl PaidVoteAdmissionRows<'a>,
    request: VoteRequest<'a>,
    now: WorldTime,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent, PagedActionError> {
    let chosen = admit(request, now, &mut Paid { rows, ctx })?;
    let action_id = request.action_id;
    match chosen {
        Ok(accepted) => Ok(ctx.construct_tick_domain_event_body(
            DomainEventParts::GovernanceVoteCast {
                voter_agent_id: accepted.voter,
                proposal_key: accepted.proposal_key,
                option: accepted.option,
                weight: accepted.weight,
            },
            maximum,
        )?),
        Err(Denied::MissingVoter(agent_id)) => Ok(ctx.construct_tick_domain_event_body(
            DomainEventParts::ActionRejected {
                action_id,
                reason: RejectReasonParts::AgentNotFound { agent_id },
            },
            maximum,
        )?),
        Err(denied) => {
            let (note, _fee) = paid_diagnostic::prepare(
                format_args!("{denied}"),
                0,
                maximum,
                "gameplay vote diagnostic allocation",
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
    }
}
