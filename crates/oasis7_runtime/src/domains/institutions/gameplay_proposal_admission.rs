//! Original ordered gameplay proposal checks over borrowed world and action data.
use crate::World;
use crate::world::event_processing::{
    GOVERNANCE_MAX_PASS_THRESHOLD_BPS, GOVERNANCE_MAX_VOTING_WINDOW_TICKS,
    GOVERNANCE_MIN_PASS_THRESHOLD_BPS, GOVERNANCE_MIN_VOTING_WINDOW_TICKS,
};
use crate::world::{paged_actions::PagedActionError, paid_diagnostic};
use crate::{Action, ActionId, DomainEvent, RejectReason, WorldTime};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, requested_btree_bytes};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, DomainEventParts, OwnedTickDomainEvent, RejectReasonParts, TickTextList,
};
use std::{collections::BTreeSet, convert::Infallible, fmt};

pub(crate) struct ProposalRequest<'a> {
    pub(crate) action_id: ActionId,
    pub(crate) proposer: &'a str,
    pub(crate) key: &'a str,
    pub(crate) title: &'a str,
    pub(crate) description: &'a str,
    pub(crate) options: &'a [String],
    pub(crate) window: u64,
    pub(crate) quorum: u64,
    pub(crate) threshold: u16,
}

impl<'a> ProposalRequest<'a> {
    pub(crate) fn from_action(action_id: ActionId, action: &'a Action) -> Option<Self> {
        let Action::OpenGovernanceProposal {
            proposer_agent_id,
            proposal_key,
            title,
            description,
            options,
            voting_window_ticks,
            quorum_weight,
            pass_threshold_bps,
        } = action
        else {
            return None;
        };
        Some(Self {
            action_id,
            proposer: proposer_agent_id,
            key: proposal_key,
            title,
            description,
            options,
            window: *voting_window_ticks,
            quorum: *quorum_weight,
            threshold: *pass_threshold_bps,
        })
    }
}

pub(crate) trait ProposalAdmissionRead {
    type Error;
    fn work(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error>;
    fn actor_exists(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn proposal_exists(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn add_option(&mut self, next_count: usize) -> Result<(), Self::Error>;
}

enum Denial<'a> {
    MissingActor(&'a str),
    AlreadyExists(&'a str),
    Invalid(&'static str),
    Window,
    Threshold,
}

impl fmt::Display for Denial<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingActor(actor) => write!(out, "agent not found: {actor}"),
            Self::AlreadyExists(proposal) => write!(out, "proposal already exists: {proposal}"),
            Self::Invalid(reason) => out.write_str(reason),
            Self::Window => write!(
                out,
                "voting_window_ticks must be within {}..={}",
                GOVERNANCE_MIN_VOTING_WINDOW_TICKS, GOVERNANCE_MAX_VOTING_WINDOW_TICKS
            ),
            Self::Threshold => write!(
                out,
                "pass_threshold_bps must be within {}..={}",
                GOVERNANCE_MIN_PASS_THRESHOLD_BPS, GOVERNANCE_MAX_PASS_THRESHOLD_BPS
            ),
        }
    }
}

struct OriginalProposal<'a> {
    request: ProposalRequest<'a>,
    options: BTreeSet<&'a str>,
    closes_at: WorldTime,
}

fn plan<'a, R: ProposalAdmissionRead>(
    mut input: ProposalRequest<'a>,
    now: WorldTime,
    source: &mut R,
) -> Result<Result<OriginalProposal<'a>, Denial<'a>>, R::Error> {
    if !source.actor_exists(input.proposer)? {
        return Ok(Err(Denial::MissingActor(input.proposer)));
    }
    source.work(1, input.key.len() as u64)?;
    input.key = input.key.trim();
    if input.key.is_empty() {
        return Ok(Err(Denial::Invalid("proposal_key cannot be empty")));
    }
    if source.proposal_exists(input.key)? {
        return Ok(Err(Denial::AlreadyExists(input.key)));
    }
    source.work(1, input.title.len() as u64)?;
    input.title = input.title.trim();
    if input.title.is_empty() {
        return Ok(Err(Denial::Invalid("proposal title cannot be empty")));
    }
    source.work(1, input.description.len() as u64)?;
    input.description = input.description.trim();
    if input.description.is_empty() {
        return Ok(Err(Denial::Invalid("proposal description cannot be empty")));
    }
    if !(GOVERNANCE_MIN_VOTING_WINDOW_TICKS..=GOVERNANCE_MAX_VOTING_WINDOW_TICKS)
        .contains(&input.window)
    {
        return Ok(Err(Denial::Window));
    }
    if input.quorum == 0 {
        return Ok(Err(Denial::Invalid("quorum_weight must be > 0")));
    }
    if !(GOVERNANCE_MIN_PASS_THRESHOLD_BPS..=GOVERNANCE_MAX_PASS_THRESHOLD_BPS)
        .contains(&input.threshold)
    {
        return Ok(Err(Denial::Threshold));
    }
    let mut options = BTreeSet::new();
    for raw in input.options {
        source.work(1, raw.len() as u64)?;
        let value = raw.trim();
        if value.is_empty() {
            continue;
        }
        let probes = 12 * (1 + options.len().max(1).ilog2()) as u64;
        source.work(probes, probes.saturating_mul(value.len() as u64))?;
        if options.contains(value) {
            continue;
        }
        source.add_option(options.len() + 1)?;
        source.work(
            probes + 12,
            (probes + 12).saturating_mul(value.len() as u64),
        )?;
        options.insert(value);
    }
    if options.len() < 2 {
        return Ok(Err(Denial::Invalid(
            "governance proposal requires at least 2 unique options",
        )));
    }
    let closes_at = now.saturating_add(input.window);
    Ok(Ok(OriginalProposal {
        request: input,
        options,
        closes_at,
    }))
}

impl ProposalAdmissionRead for &World {
    type Error = Infallible;

    fn work(&mut self, _: u64, _: u64) -> Result<(), Self::Error> {
        Ok(())
    }

    fn actor_exists(&mut self, id: &str) -> Result<bool, Self::Error> {
        Ok(self.state.agents.contains_key(id))
    }

    fn proposal_exists(&mut self, id: &str) -> Result<bool, Self::Error> {
        Ok(self.state.governance_proposals.contains_key(id))
    }

    fn add_option(&mut self, _: usize) -> Result<(), Self::Error> {
        Ok(())
    }
}

pub(crate) fn admit_hot(world: &World, input: ProposalRequest<'_>) -> DomainEvent {
    let action_id = input.action_id;
    let mut source = world;
    match plan(input, world.state.time, &mut source) {
        Ok(Ok(proposal)) => {
            let input = proposal.request;
            DomainEvent::GovernanceProposalOpened {
                proposer_agent_id: input.proposer.into(),
                proposal_key: input.key.into(),
                title: input.title.into(),
                description: input.description.into(),
                options: proposal.options.into_iter().map(str::to_owned).collect(),
                voting_window_ticks: input.window,
                closes_at: proposal.closes_at,
                quorum_weight: input.quorum,
                pass_threshold_bps: input.threshold,
            }
        }
        Ok(Err(reason)) => DomainEvent::ActionRejected {
            action_id,
            reason: match reason {
                Denial::MissingActor(actor) => RejectReason::AgentNotFound {
                    agent_id: actor.into(),
                },
                _ => RejectReason::RuleDenied {
                    notes: vec![reason.to_string()],
                },
            },
        },
        Err(never) => match never {},
    }
}

struct PaidSource<'a, 'ctx, C, A, P> {
    ctx: &'a mut ControlPageContext<'ctx, C>,
    actors: A,
    proposals: P,
    nodes: Option<MemoryReservation>,
    maximum: usize,
}

impl<'ctx, C, A, P> ProposalAdmissionRead for PaidSource<'_, 'ctx, C, A, P>
where
    C: FnMut() -> bool,
    A: FnMut(&str, &mut ControlPageContext<'ctx, C>) -> Result<bool, PagedActionError>,
    P: FnMut(&str, &mut ControlPageContext<'ctx, C>) -> Result<bool, PagedActionError>,
{
    type Error = PagedActionError;

    fn work(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error> {
        self.ctx.charge_work(visits, bytes).map_err(Into::into)
    }

    fn actor_exists(&mut self, id: &str) -> Result<bool, Self::Error> {
        (self.actors)(id, self.ctx)
    }

    fn proposal_exists(&mut self, id: &str) -> Result<bool, Self::Error> {
        (self.proposals)(id, self.ctx)
    }

    fn add_option(&mut self, next_count: usize) -> Result<(), Self::Error> {
        let needed = requested_btree_bytes::<&str, ()>(next_count)
            .filter(|bytes| *bytes <= self.maximum)
            .ok_or(PagedActionError::Invalid(
                "governance proposal option extent",
            ))?;
        let reserved = self.nodes.as_ref().map_or(0, MemoryReservation::bytes);
        if needed > reserved {
            let mut added = self
                .ctx
                .memory_budget()
                .reserve(needed - reserved, MemoryClass::Ordinary)?;
            if let Some(nodes) = self.nodes.as_mut() {
                nodes.merge(&mut added).map_err(PagedActionError::Invalid)?;
            } else {
                self.nodes = Some(added);
            }
        }
        Ok(())
    }
}

// dark: #8600 passes the real admitted Actor and proposal owners into this action.
pub(crate) fn prepare_paid<'ctx, C: FnMut() -> bool>(
    input: ProposalRequest<'_>,
    now: WorldTime,
    maximum: usize,
    actors: impl FnMut(&str, &mut ControlPageContext<'ctx, C>) -> Result<bool, PagedActionError>,
    proposals: impl FnMut(&str, &mut ControlPageContext<'ctx, C>) -> Result<bool, PagedActionError>,
    ctx: &mut ControlPageContext<'ctx, C>,
) -> Result<OwnedTickDomainEvent, PagedActionError> {
    ctx.contribute(|ctx| {
        ctx.qualify_owned_control_allocations()?;
        let action_id = input.action_id;
        let mut source = PaidSource {
            ctx,
            actors,
            proposals,
            nodes: None,
            maximum,
        };
        match plan(input, now, &mut source)? {
            Ok(proposal) => {
                let count = proposal.options.len();
                let bytes = count
                    .checked_mul(size_of::<&str>())
                    .filter(|bytes| *bytes <= maximum)
                    .ok_or(PagedActionError::Invalid(
                        "governance proposal option view extent",
                    ))?;
                source.work(count as u64, bytes as u64)?;
                let _view = source
                    .ctx
                    .memory_budget()
                    .reserve(bytes, MemoryClass::Ordinary)?;
                let mut options = Vec::with_capacity(count);
                if options.capacity() != count {
                    return Err(PagedActionError::Invalid(
                        "governance proposal option view capacity",
                    ));
                }
                options.extend(proposal.options.iter().copied());
                let input = proposal.request;
                Ok(source.ctx.construct_tick_domain_event_body(
                    DomainEventParts::GovernanceProposalOpened {
                        proposer_agent_id: input.proposer,
                        proposal_key: input.key,
                        title: input.title,
                        description: input.description,
                        options: TickTextList::Texts(&options),
                        voting_window_ticks: input.window,
                        closes_at: proposal.closes_at,
                        quorum_weight: input.quorum,
                        pass_threshold_bps: input.threshold,
                    },
                    maximum,
                )?)
            }
            Err(Denial::MissingActor(agent_id)) => {
                Ok(source.ctx.construct_tick_domain_event_body(
                    DomainEventParts::ActionRejected {
                        action_id,
                        reason: RejectReasonParts::AgentNotFound { agent_id },
                    },
                    maximum,
                )?)
            }
            Err(reason) => {
                let (note, _fee) = paid_diagnostic::prepare(
                    format_args!("{reason}"),
                    size_of::<String>(),
                    maximum,
                    "governance proposal diagnostic extent",
                    source.ctx,
                )?;
                Ok(source.ctx.construct_tick_domain_event_body(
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
    })
}
