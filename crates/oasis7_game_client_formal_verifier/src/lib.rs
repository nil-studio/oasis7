//! Pure deterministic formal read proof traits, verifiers, and capability views without HTTP transport.
pub use oasis7_client_api::world_service as authority;

/// Process-local identity of an explicitly configured reader. It is neither
/// serializable nor a world/commit proof, and cannot be constructed from wire data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadAuthorityId(pub String);

impl ReadAuthorityId {
    /// Stable local cache partition only. This digest cannot bind or authenticate
    /// a view and must never be treated as a serialized authority credential.
    pub fn cache_partition_key(&self) -> &str {
        &self.0
    }
}

pub mod formal_business;
pub mod formal_read;
pub mod membership;
pub mod read_projection;
pub mod verified_world_view;
pub mod world_service_profile;

pub mod world_service_client {
    pub use crate::world_service_profile::*;
}
