//! Bind the SDK's World Service port to the full host projection.
//! Callers naming a trait bound use `WorldServicePort<ServiceClientProfile>`.
pub use oasis7_game_client::world_service_client::{
    FormalReadTrustConfigV1, WorldServiceAgentSignerConfig, WorldServiceClientConfig,
    WorldServicePort,
};
pub use oasis7_game_client::{WorldServiceClientError, WorldServiceQueryState};

/// Compatibility projection adapter. Contract, correlation and validation are
/// owned by API/Game Client; server projection is retained for local World callers.
pub type ServiceClientProfile = oasis7_game_client::legacy_profile::LegacyClientProfile<
    crate::projection::WorldServiceProjection,
>;
pub type RemoteWorldServiceClient =
    oasis7_game_client::world_service_client::RemoteWorldServiceClient<ServiceClientProfile>;

#[cfg(test)]
#[path = "client_cooldown_tests.rs"]
mod cooldown_tests;
#[cfg(test)]
#[path = "client_formal_operation_tests.rs"]
mod formal_operation_tests;
