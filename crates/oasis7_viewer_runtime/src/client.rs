//! Viewer client protocol and native read transport. Authority lives in the world service.
pub mod viewer {
    pub use oasis7_client_api::viewer_auth::*;
    pub use oasis7_client_api::viewer_protocol::*;
    pub use oasis7_viewer_codec::ClientViewerResponse as ViewerResponse;
}
#[cfg(not(target_arch = "wasm32"))]
pub use oasis7_game_client::viewer_web_bridge::{
    ViewerWebBridge, ViewerWebBridgeConfig, ViewerWebBridgeError,
};
