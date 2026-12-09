use super::*;

impl World {
    pub(super) fn action_to_event_gameplay_governance(
        &self,
        action_id: ActionId,
        action: &Action,
    ) -> Result<WorldEventBody, WorldError> {
        match action {
            Action::OpenGovernanceProposal { .. } => Ok(WorldEventBody::Domain(
                crate::world::gameplay_proposal_admission::admit_hot(
                    self,
                    crate::world::gameplay_proposal_admission::ProposalRequest::from_action(
                        action_id, action,
                    )
                    .expect("open governance proposal action"),
                ),
            )),
            Action::CastGovernanceVote {
                voter_agent_id,
                proposal_key,
                option,
                weight,
            } => Ok(WorldEventBody::Domain(
                crate::world::gameplay_vote_admission::vote_admission_hot(
                    self,
                    crate::world::gameplay_vote_admission::VoteRequest {
                        action_id,
                        voter: voter_agent_id,
                        proposal_key,
                        option,
                        weight: *weight,
                    },
                ),
            )),
            Action::ResolveCrisis {
                resolver_agent_id,
                crisis_id,
                strategy,
                success,
            } => self.resolve_crisis_action_to_event(
                action_id,
                resolver_agent_id,
                crisis_id,
                strategy,
                *success,
            ),
            Action::GrantMetaProgress {
                operator_agent_id,
                target_agent_id,
                track,
                points,
                achievement_id,
            } => self.grant_meta_progress_action_to_event(
                action_id,
                operator_agent_id,
                target_agent_id,
                track,
                *points,
                achievement_id.as_deref(),
            ),
            _ => unreachable!("unsupported variant reached its specialized dispatcher"),
        }
    }
}
