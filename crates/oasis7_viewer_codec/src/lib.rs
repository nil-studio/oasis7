//! Viewer presentation decoding is independent of execution and persistence.
mod client_codec;
pub use client_codec::{
    ClientViewerResponse, ClientWorldEvent, ClientWorldSnapshot, decode_client_viewer_response,
    is_client_agent_spoke_event,
};

// Existing server consumers retain their exact encoding during staged cutover.
#[cfg(feature = "legacy-server")]
mod legacy_codec;
#[cfg(feature = "legacy-server")]
pub use legacy_codec::*;
#[cfg(all(test, any(feature = "legacy-server", feature = "test_tier_required")))]
#[path = "tests.rs"]
mod tests;
