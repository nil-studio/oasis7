//! Pure formal-profile contracts and cryptographic verification; no storage services.

#![warn(unreachable_pub)]

pub mod controlled_authority;
pub use oasis7_formal_incremental::incremental_value;

pub use oasis7_formal_incremental::snapshot_delta;

pub use oasis7_formal_execution::native_environment;

pub use oasis7_formal_execution::incremental_execution;
pub use oasis7_formal_incremental::incremental_record_root;
pub use oasis7_formal_incremental::incremental_state;
pub(crate) use oasis7_formal_incremental::merkle;

pub use oasis7_formal_execution::incremental_artifacts;
pub use oasis7_formal_execution::incremental_history;
pub use oasis7_formal_execution::incremental_runtime_history_manifest;
pub mod incremental_schedule;

pub mod incremental_material;

pub use oasis7_formal_incremental::incremental_scratch_counter;

pub mod incremental_business_output;
pub mod incremental_projection_sidecar;
pub mod incremental_retention;
pub mod provider_material;
