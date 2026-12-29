use super::World;
use crate::{ActionId, DomainEvent, RejectReason, WorldError, WorldEventBody};
pub(super) use oasis7_runtime_paged_domain_steps::world::claim_release_admission::*;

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
            owner_account_id: None,
            owner_auth_nonce: None,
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
