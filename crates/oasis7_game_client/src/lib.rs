//! Game Client CLI entrypoints, self-entry/cold-entry shells, and dev-test/broker adapters.
pub(crate) use oasis7_client_storage::operation_store;
#[cfg(unix)]
pub(crate) use oasis7_client_storage::private_storage;
#[cfg(unix)]
pub(crate) use oasis7_game_client_identity::identity_client;
#[cfg(unix)]
pub(crate) use oasis7_game_client_identity::request_deadline;
#[cfg(any(unix, windows))]
pub(crate) use oasis7_game_client_sdk::orthogonal_native_cli;
pub(crate) use oasis7_game_client_sdk::{
    bounded_wait, device_client, native_tools, task_lifecycle,
};

#[cfg(unix)]
pub mod account_service_identity;
#[cfg(unix)]
mod cold_entry;
pub mod commands;
#[cfg(unix)]
pub mod dev_test_catalog;
#[cfg(unix)]
pub mod dev_test_local_adapter;
#[cfg(all(unix, feature = "hosted-custody"))]
pub mod dev_test_operations;
#[cfg(all(unix, not(feature = "hosted-custody")))]
#[path = "dev_test_operations_stub.rs"]
pub mod dev_test_operations;
#[cfg(unix)]
pub mod dev_test_private_config;
#[cfg(unix)]
pub mod dev_test_service;
#[cfg(unix)]
mod dev_test_service_cli;
#[cfg(unix)]
mod identity_cli;
#[cfg(unix)]
mod participant_cli;
#[cfg(unix)]
pub mod runtime_broker;
#[cfg(unix)]
mod runtime_broker_cli;
#[cfg(unix)]
pub mod self_entry;
#[cfg(all(test, unix))]
mod test_support;
