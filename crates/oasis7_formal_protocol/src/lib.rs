//! Pure formal-profile contracts and cryptographic verification; no storage services.

// The fixture probe imports exactly the same source through the public crate API.
#[cfg(any(test, feature = "test-support"))]
extern crate self as oasis7_formal_protocol;
pub mod bft;
pub mod controlled_authority;
pub mod incremental_value;

pub mod snapshot_delta;

pub mod native_environment;

pub mod incremental_execution;
pub mod incremental_record_root;
pub mod incremental_state;
mod merkle;

pub mod incremental_artifacts;
pub mod incremental_history;
pub mod incremental_runtime_history_manifest;
pub mod incremental_schedule;

pub mod incremental_material;

pub mod incremental_scratch_counter;

pub mod incremental_business_output;
pub mod incremental_projection_sidecar;
pub mod incremental_retention;
pub mod provider_material;
