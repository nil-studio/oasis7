use std::convert::Infallible;
use crate::{DomainEvent, RejectReason, World};
pub(crate) use oasis7_runtime_paged_domain_steps::domains::institutions::gameplay_proposal_admission::*;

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
