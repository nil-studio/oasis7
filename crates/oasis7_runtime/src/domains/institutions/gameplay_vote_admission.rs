use crate::{DomainEvent, RejectReason, World};
pub(crate) use oasis7_runtime_paged_domain_steps::domains::institutions::gameplay_vote_admission::*;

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
