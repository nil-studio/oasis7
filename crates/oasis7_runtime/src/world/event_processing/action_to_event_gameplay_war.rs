use super::*;

impl World {
    pub(super) fn action_to_event_gameplay_war(
        &self,
        action_id: ActionId,
        action: &Action,
    ) -> Result<WorldEventBody, WorldError> {
        Ok(crate::world::war_declaration_admission::hot_declaration(
            self, action_id, action,
        ))
    }
}
