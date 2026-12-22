//! Viewer protocol types for native and browser clients. Authority lives in the world service.
pub mod viewer {
    pub use oasis7_client_api::viewer_auth::*;
    pub use oasis7_client_api::viewer_protocol::*;
    pub use oasis7_viewer_codec::ClientViewerResponse as ViewerResponse;
}
