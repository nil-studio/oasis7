//! Game Client CLI entrypoints, self-entry/cold-entry shells, and thin CLI command dispatchers.
pub(crate) use oasis7_client_storage::operation_store;
#[cfg(unix)]
pub(crate) use oasis7_client_storage::private_storage;
#[cfg(unix)]
pub(crate) use oasis7_game_client_dev_test::{
    account_service_identity, dev_test_catalog, dev_test_local_adapter, dev_test_service,
    runtime_broker,
};
#[cfg(unix)]
pub(crate) use oasis7_game_client_identity::{identity_client, request_deadline};
#[cfg(any(unix, windows))]
pub(crate) use oasis7_game_client_sdk::orthogonal_native_cli;
pub(crate) use oasis7_game_client_sdk::{
    bounded_wait, device_client, native_tools, task_lifecycle,
};

#[cfg(unix)]
mod cold_entry;
pub mod commands;
#[cfg(unix)]
mod dev_test_service_cli;
#[cfg(unix)]
mod identity_cli;
#[cfg(unix)]
mod participant_cli;
#[cfg(unix)]
mod runtime_broker_cli;
#[cfg(unix)]
pub mod self_entry;
#[cfg(all(test, unix))]
mod test_support;
