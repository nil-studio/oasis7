use super::*;

impl World {
    pub(super) fn resolve_crisis_action_to_event(
        &self,
        action_id: ActionId,
        resolver_agent_id: &str,
        crisis_id: &str,
        strategy: &str,
        success: bool,
    ) -> Result<WorldEventBody, WorldError> {
        use crate::world::gameplay_crisis_admission::{CrisisRequest, admit_hot};
        Ok(WorldEventBody::Domain(admit_hot(
            CrisisRequest {
                action_id,
                resolver: resolver_agent_id,
                crisis_id,
                strategy,
                success,
            },
            &self.state,
        )))
    }
}
