//! Borrow only the delegation fact selected from the caller's pinned world.
//! Admission, delivery checks and denial responses stay with each service.
use oasis7_agent_api::world_quote::AgentDelegationAuthorizationV1;

#[cfg(unix)]
#[path = "formal_live_starter_scope.rs"]
pub(crate) mod formal;

pub(crate) fn is_active_object_delegation(
    entry: &AgentDelegationAuthorizationV1,
    object_id: &str,
    action_kind: &str,
) -> bool {
    !entry.grant.revoked
        && entry.grant.object_id == object_id
        && entry
            .grant
            .action_kinds
            .iter()
            .any(|kind| kind == action_kind)
}
