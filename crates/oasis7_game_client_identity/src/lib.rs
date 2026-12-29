//! Scoped request deadlines, native CAS blob HTTP transport, and hosted identity/participant clients.

#[cfg(all(test, any(unix, windows)))]
use oasis7_client_api::world_service::WorldIdentity;
pub use oasis7_game_client_formal::formal_read_http_client;

#[cfg(any(unix, test, feature = "test-support"))]
#[doc(hidden)]
pub mod fresh_submit_timing;
#[cfg(unix)]
pub mod identity_client;
#[cfg(not(target_arch = "wasm32"))]
pub mod native_blob_download;
#[cfg(not(target_arch = "wasm32"))]
pub mod native_blob_upload;
pub mod request_deadline;

#[cfg(test)]
mod test_support;
