//! Chain host configuration and native runtime implementation.
//!
//! `execution_config` remains available without the network host feature.
//! The native host is compiled into this library so entry-point-only changes can
//! reuse its compiled implementation.

#[cfg(not(target_arch = "wasm32"))]
pub mod execution_config;

#[cfg(not(target_arch = "wasm32"))]
mod local_server_error;
#[cfg(not(target_arch = "wasm32"))]
pub use local_server_error::LocalServerError;

#[cfg(target_os = "linux")]
pub use stage_s1_intent_classification::factory_runtime::local_runtime::{
    GatewayError, LocalWorker, StageS1Local, run_stage_s1_local, stage_s1_local_identity,
};

#[cfg(not(target_arch = "wasm32"))]
pub mod viewer_demo;
#[cfg(not(target_arch = "wasm32"))]
pub mod viewer_server;

#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
include!("host.rs");

#[cfg(not(target_arch = "wasm32"))]
pub mod bft_read4_successor_cut_adapter;
#[cfg(not(target_arch = "wasm32"))]
pub mod bft_successor_rotation_adapter;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_cognition_history_store;

#[cfg(unix)]
pub mod issuer_evidence_server;

#[cfg(not(target_arch = "wasm32"))]
pub mod stage_s1_snapshot_source;

#[cfg(not(target_arch = "wasm32"))]
// dark: #8601 connects the current-session authenticator to the sole writer.
#[allow(dead_code)]
mod stage_s1_intent_verification;

#[cfg(not(target_arch = "wasm32"))]
// dark: #8601 connects private pre-CAS classification to Runtime batch admission.
#[allow(dead_code)]
mod stage_s1_intent_classification;
