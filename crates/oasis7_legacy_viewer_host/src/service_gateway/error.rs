use std::fmt;

/// Startup errors for authenticated sessions and isolated offline diagnostics.
#[derive(Debug)]
pub(super) enum GatewayStartError {
    WorldWriterLock(String),
    Other(String),
}

impl GatewayStartError {
    /// Offline diagnostics reserve exit 75 for lock acquisition failures.
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::WorldWriterLock(_) => 75,
            Self::Other(_) => 1,
        }
    }
}

impl fmt::Display for GatewayStartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WorldWriterLock(reason) => write!(f, "world writer lock unavailable: {reason}"),
            Self::Other(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for GatewayStartError {}

impl From<String> for GatewayStartError {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

impl From<&str> for GatewayStartError {
    fn from(message: &str) -> Self {
        Self::Other(message.to_owned())
    }
}
