//! Authenticated and native Game Client SDK, executor gateway, task lifecycle, and bounded wait primitives.
#[cfg(test)]
use oasis7_client_api::world_service as authority;
pub use oasis7_client_api::world_service::*;
#[cfg(unix)]
pub use oasis7_client_storage::private_storage;
pub use oasis7_client_storage::{operation_store, private_key_file};
#[cfg(unix)]
pub use oasis7_game_client_formal::TransportExecutorGateway;
pub use oasis7_game_client_formal::{
    FormalBftHeaderReadClientConfigV4, FormalBftHeaderReadClientV4, FormalBftHeaderReadVerifierV4,
    FormalBftOriginalSuccessorCutPinV1, FormalBftReadClientConfigV2, FormalBftReadClientConfigV3,
    FormalBftReadClientV2, FormalBftReadClientV3, FormalBftReadVerifierV2, FormalBftReadVerifierV3,
    VerifiedFormalBftHeaderReadPageV4, VerifiedFormalBftReadPageV2, VerifiedFormalBftReadPageV3,
    WorldServiceClientConfig, WorldServiceClientError, WorldServiceQueryState,
    WorldServiceTransport, checkpoint_trust, cooldown, formal_http, formal_read,
    formal_read_http_client, formal_sync_exchange, quote_error_category, read_projection,
    remote_world_service, world_service_client,
};
pub use oasis7_game_client_formal_verifier::{formal_business, membership, verified_world_view};
pub(crate) use oasis7_game_client_identity::request_deadline;
#[cfg(unix)]
pub(crate) use oasis7_game_client_identity::{fresh_submit_timing, identity_client};
#[cfg(test)]
use std::time::Duration;

pub mod bounded_wait;
pub mod device_client;
#[cfg(unix)]
pub mod executor_gateway;
mod feedback;
#[cfg(not(target_arch = "wasm32"))]
pub mod game_read_api;
pub mod native_tools;
pub mod operation_lifecycle;
#[cfg(any(unix, windows))]
pub mod orthogonal_native_cli;
#[cfg(any(unix, windows))]
pub mod orthogonal_native_client;
mod task_client;
pub mod task_lifecycle;
pub mod task_original_view;
mod task_quotes;
mod verified_task_view;

pub use task_client::WorldServiceTaskClient;
pub use task_quotes::TaskQuoteClient;
pub use verified_task_view::{
    AuthorizedFeedbackRecord, TaskWorldProjection, VerifiedTaskWorldView,
};

#[cfg(all(test, any(unix, windows)))]
mod skill_contract_tests;
#[cfg(all(test, any(unix, windows)))]
mod test_directory;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;
