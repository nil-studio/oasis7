//! Native release admission from borrowed, caller-qualified actor and claim rows.
use crate::AgentClaimState;
use oasis7_world_state::world::agent_claim_light_lifecycle_publication::{
    ClaimReleaseDates, ClaimReleaseFailure, prepare_claim_release,
};
use std::fmt;

pub enum ReleaseDenial<'a> {
    MissingAgent(&'a str),
    Rule(ReleaseRule<'a>),
    Replay(ClaimReleaseFailure<'a>),
}

pub enum ReleaseRule<'a> {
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

pub struct ReleaseRequest<'a> {
    pub claimer: &'a str,
    pub target: &'a str,
    pub claim: &'a AgentClaimState,
    pub dates: ClaimReleaseDates,
}

pub fn decide_release<'a>(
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
