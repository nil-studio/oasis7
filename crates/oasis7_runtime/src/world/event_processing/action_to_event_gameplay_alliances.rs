use super::*;
use crate::world::gameplay_alliance_admission::{MembershipChange, hot_form, hot_membership};

impl World {
    pub(super) fn action_to_event_gameplay_alliances(
        &self,
        action_id: ActionId,
        action: &Action,
    ) -> Result<WorldEventBody, WorldError> {
        Ok(match action {
            Action::FormAlliance { .. } => hot_form(self, action_id, action),
            Action::JoinAlliance {
                operator_agent_id,
                alliance_id,
                member_agent_id,
            } => hot_membership(
                self,
                action_id,
                operator_agent_id,
                alliance_id,
                MembershipChange::Join(member_agent_id),
            ),
            Action::LeaveAlliance {
                operator_agent_id,
                alliance_id,
                member_agent_id,
            } => hot_membership(
                self,
                action_id,
                operator_agent_id,
                alliance_id,
                MembershipChange::Leave(member_agent_id),
            ),
            Action::DissolveAlliance {
                operator_agent_id,
                alliance_id,
                reason,
            } => hot_membership(
                self,
                action_id,
                operator_agent_id,
                alliance_id,
                MembershipChange::Dissolve(reason),
            ),
            _ => unreachable!("unsupported variant reached its specialized dispatcher"),
        })
    }
}
