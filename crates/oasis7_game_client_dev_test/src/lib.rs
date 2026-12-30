//! Game Client dev-test service, account-service identity, and runtime broker library modules.
#[cfg(all(unix, feature = "hosted-custody"))]
pub(crate) use oasis7_client_storage::operation_store;
#[cfg(unix)]
pub(crate) use oasis7_client_storage::private_storage;
#[cfg(unix)]
pub(crate) use oasis7_game_client_identity::{identity_client, request_deadline};
#[cfg(unix)]
pub(crate) use oasis7_game_client_sdk::{device_client, native_tools};

#[cfg(unix)]
pub mod account_service_identity;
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
pub mod runtime_broker;
