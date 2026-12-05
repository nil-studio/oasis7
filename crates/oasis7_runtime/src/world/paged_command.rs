//! Whole indexed command preparation uses the same World and transaction.
#[path = "paged_command_authorization.rs"]
pub(in crate::world) mod authorization;
use crate::world::capability_authorization_command_stage::IndexedCommandParts;
use authorization::PreparedCommandAuthorization;
use oasis7_proto::memory_budget::ReservedValue;
use oasis7_world_state::capability_authorization::CapabilityAuthorizationAuditReceipt;

pub(in crate::world) struct PreparedIndexedCommand {
    pub(in crate::world) audit: ReservedValue<CapabilityAuthorizationAuditReceipt>,
    pub(in crate::world) contribution: Option<(IndexedCommandParts, PreparedCommandAuthorization)>,
}

#[path = "paged_command_fields.rs"]
pub(super) mod fields;
