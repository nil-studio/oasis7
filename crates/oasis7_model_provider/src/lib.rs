//! Hosted connection management and simulator model inference.
//! Browser BYOK connects directly from the browser. The management API
//! does not retain provider credentials or send inference requests.
pub mod connection;
pub mod preset;

/// Legacy simulator compatibility; never used by session-scoped BYOK.
pub mod legacy;
#[cfg(not(target_arch = "wasm32"))]
pub mod legacy_model_adapter;
// Preserve the existing simulator and explicit legacy test API.
pub use legacy::*;
