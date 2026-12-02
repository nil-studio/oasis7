//! Viewer presentation decoding is independent of execution and persistence.
mod client_codec;
pub use client_codec::{
    ClientViewerResponse, ClientWorldEvent, ClientWorldSnapshot, decode_client_viewer_response,
    is_client_agent_spoke_event,
};
