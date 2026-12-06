//! Chain host configuration and native runtime implementation.
//!
//! `execution_config` remains available without the network host feature.
//! The native host is compiled into this library so entry-point-only changes can
//! reuse its compiled implementation.

#[cfg(not(target_arch = "wasm32"))]
pub mod execution_config;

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

// transitional: #8429 (retired in PR 2/2)
#[cfg(all(not(target_arch = "wasm32"), any(test, feature = "legacy-viewer-host")))]
pub use oasis7_legacy_viewer_host::{
    GeoPos, ViewerServer, ViewerServerConfig, ViewerServerError, ViewerWebBridge,
    ViewerWebBridgeConfig, ViewerWebBridgeError, native_viewer_codec, viewer,
};
