//! Bind the formal World Service port to the full host projection.
//! Callers naming a trait bound use `WorldServicePort<WorldServiceProjection>`.
pub use oasis7_game_client_formal::world_service_client::{
    FormalReadTrustConfigV1, WorldServiceAgentSignerConfig, WorldServiceClientConfig,
    WorldServicePort,
};
pub use oasis7_game_client_formal::{WorldServiceClientError, WorldServiceQueryState};

/// Host reads keep the concrete projection codec and the formal reader's Provider checks.
pub type RemoteWorldServiceClient =
    oasis7_game_client_formal::world_service_client::RemoteWorldServiceClient<
        crate::projection::WorldServiceProjection,
    >;

// tier_full(network): End-to-end world-service HTTP client & lifecycle transport suite (>= 300 LOC)
#[cfg(all(test, feature = "test_tier_full"))]
#[path = "client_cooldown_tests.rs"]
mod cooldown_tests;
// tier_full(network): End-to-end world-service HTTP client & lifecycle transport suite (>= 300 LOC)
#[cfg(all(test, feature = "test_tier_full"))]
#[path = "client_formal_operation_tests.rs"]
mod formal_operation_tests;
