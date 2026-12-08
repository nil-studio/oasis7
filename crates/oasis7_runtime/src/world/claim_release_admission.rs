//! Native release admission from borrowed, caller-qualified actor and claim rows.
use super::World;
use crate::{ActionId, AgentClaimState, DomainEvent, RejectReason, WorldError, WorldEventBody};
use oasis7_world_state::world::agent_claim_light_lifecycle_publication::{
    ClaimReleaseDates, ClaimReleaseFailure, prepare_claim_release,
};
use std::fmt;

pub(super) enum ReleaseDenial<'a> {
    MissingAgent(&'a str),
    Rule(ReleaseRule<'a>),
    Replay(ClaimReleaseFailure<'a>),
}

pub(super) enum ReleaseRule<'a> {
    Missing {
        target: &'a str,
    },
    OwnerMismatch {
        target: &'a str,
        owner: &'a str,
        claimer: &'a str,
    },
}

impl fmt::Display for ReleaseRule<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing { target } => {
                write!(out, "agent claim not found: target_agent_id={target}")
            }
            Self::OwnerMismatch {
                target,
                owner,
                claimer,
            } => write!(
                out,
                "agent claim owner mismatch: target_agent_id={target} owner={owner} claimer={claimer}"
            ),
        }
    }
}

pub(super) struct ReleaseRequest<'a> {
    pub claimer: &'a str,
    pub target: &'a str,
    pub claim: &'a AgentClaimState,
    pub dates: ClaimReleaseDates,
}

pub(super) fn decide_release<'a>(
    claimer: &'a str,
    target: &'a str,
    claim: Option<&'a AgentClaimState>,
    epoch: u64,
) -> Result<ReleaseRequest<'a>, ReleaseDenial<'a>> {
    let claim = claim.ok_or(ReleaseDenial::Rule(ReleaseRule::Missing { target }))?;
    let ready = epoch.saturating_add(claim.release_cooldown_epochs);
    let dates =
        prepare_claim_release(claim, claimer, target, epoch, ready).map_err(
            |reason| match reason {
                ClaimReleaseFailure::OwnerMismatch {
                    target,
                    owner,
                    claimer,
                } => ReleaseDenial::Rule(ReleaseRule::OwnerMismatch {
                    target,
                    owner,
                    claimer,
                }),
                reason => ReleaseDenial::Replay(reason),
            },
        )?;
    Ok(ReleaseRequest {
        claimer,
        target,
        claim,
        dates,
    })
}

pub(super) fn hot_release(
    world: &World,
    action_id: ActionId,
    claimer: &str,
    target: &str,
) -> WorldEventBody {
    let decision = if world.state.agents.contains_key(claimer) {
        decide_release(
            claimer,
            target,
            world.state.agent_claims.get(target),
            world.current_governance_epoch(),
        )
    } else {
        Err(ReleaseDenial::MissingAgent(claimer))
    };
    let body = match decision {
        Ok(request) => DomainEvent::AgentClaimReleaseRequested {
            claimer_agent_id: request.claimer.into(),
            target_agent_id: request.target.into(),
            requested_at_epoch: request.dates.requested_at_epoch,
            ready_at_epoch: request.dates.ready_at_epoch,
        },
        Err(denial) => DomainEvent::ActionRejected {
            action_id,
            reason: match denial {
                ReleaseDenial::MissingAgent(agent_id) => RejectReason::AgentNotFound {
                    agent_id: agent_id.into(),
                },
                ReleaseDenial::Rule(rule) => RejectReason::RuleDenied {
                    notes: vec![rule.to_string()],
                },
                ReleaseDenial::Replay(reason) => {
                    let error = WorldError::ResourceBalanceInvalid {
                        reason: reason.to_string(),
                    };
                    RejectReason::RuleDenied {
                        notes: vec![format!("release agent claim rejected: {error:?}")],
                    }
                }
            },
        },
    };
    WorldEventBody::Domain(body)
}
