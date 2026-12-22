//! Connection settings for clients that still configure a separate Viewer.
//! The legacy host owns listeners, protocol handling and WebSocket sessions.
use crate::game_read_api::{GameReadClient, validate_game_reader};

#[derive(Debug, Clone)]
pub struct ViewerWebBridgeConfig {
    pub bind_addr: String,
    pub upstream_addr: String,
}

impl ViewerWebBridgeConfig {
    pub fn new(bind_addr: impl Into<String>, upstream_addr: impl Into<String>) -> Self {
        Self {
            bind_addr: bind_addr.into(),
            upstream_addr: upstream_addr.into(),
        }
    }

    pub fn validate_game_reader(&self, client: &GameReadClient) -> Result<(), String> {
        let bind: std::net::SocketAddr = self
            .bind_addr
            .parse()
            .map_err(|_| "Game API bootstrap requires a loopback IP bind")?;
        if !bind.ip().is_loopback() {
            return Err("Game API bootstrap requires a loopback IP bind".into());
        }
        validate_game_reader(client)
    }
}
