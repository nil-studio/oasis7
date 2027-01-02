use super::*;

impl World {
    pub(super) fn action_to_event_gameplay_claims(
        &self,
        action_id: ActionId,
        action: &Action,
    ) -> Result<WorldEventBody, WorldError> {
        match action {
            Action::ClaimStarterOc {
                agent_id,
                player_id,
                public_key,
                ..
            } => Ok(crate::world::starter_claim_admission::hot_starter_claim(
                &self.state,
                action_id,
                agent_id,
                player_id,
                public_key.as_deref(),
            )),
            Action::ClaimAgent { .. } => {
                crate::world::claim_acquisition_admission::hot_claim(self, action_id, action)
            }
            Action::ReleaseAgentClaim { .. } => Ok(
                crate::world::claim_release_admission::hot_release(self, action_id, action),
            ),
            _ => unreachable!("unsupported variant reached its specialized dispatcher"),
        }
    }
}
