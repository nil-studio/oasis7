//! Native and authenticated Game Client SDK, CLI entrypoints, and task runtime adapters.
#[cfg(test)]
use oasis7_client_api::world_service as authority;
pub use oasis7_client_api::world_service::*;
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
#[cfg(test)]
use std::time::Duration;

#[cfg(unix)]
pub mod executor_gateway;
#[cfg(unix)]
mod identity_cli;
#[cfg(unix)]
pub mod identity_client;
pub mod operation_lifecycle;
#[cfg(unix)]
mod participant_cli;

pub use oasis7_client_storage::private_key_file;
#[cfg(unix)]
pub use oasis7_client_storage::private_storage;

mod task_client;
mod task_quotes;
pub use task_client::WorldServiceTaskClient;
pub use task_quotes::TaskQuoteClient;

pub use oasis7_client_storage::operation_store;

mod verified_task_view;
pub use verified_task_view::{
    AuthorizedFeedbackRecord, TaskWorldProjection, VerifiedTaskWorldView,
};

pub mod commands;
pub mod device_client;
pub mod task_lifecycle;

#[cfg(test)]
mod tests;

#[cfg(all(test, any(unix, windows)))]
mod test_directory;

mod feedback;

pub mod task_original_view;

#[cfg(unix)]
pub mod runtime_broker;
#[cfg(unix)]
mod runtime_broker_cli;

#[cfg(unix)]
mod cold_entry;

#[cfg(unix)]
pub mod self_entry;

#[cfg(unix)]
pub mod dev_test_service;
#[cfg(unix)]
mod dev_test_service_cli;

#[cfg(unix)]
pub mod account_service_identity;
#[cfg(unix)]
pub mod dev_test_catalog;
#[cfg(unix)]
pub mod dev_test_private_config;

#[cfg(all(unix, feature = "hosted-custody"))]
pub mod dev_test_operations;
#[cfg(all(unix, not(feature = "hosted-custody")))]
#[path = "dev_test_operations_stub.rs"]
pub mod dev_test_operations;

pub mod request_deadline;

#[cfg(unix)]
pub mod dev_test_local_adapter;

#[cfg(any(unix, test))]
mod fresh_submit_timing;

#[cfg(not(target_arch = "wasm32"))]
pub mod game_read_api;

#[cfg(any(unix, windows))]
pub mod orthogonal_native_client;

#[cfg(any(unix, windows))]
pub mod orthogonal_native_cli;

#[cfg(not(target_arch = "wasm32"))]
pub mod native_blob_download;

#[cfg(not(target_arch = "wasm32"))]
pub mod native_blob_upload;

pub mod native_tools;

pub mod bounded_wait;

#[cfg(all(test, any(unix, windows)))]
mod skill_contract_tests;

#[cfg(test)]
mod test_support;
