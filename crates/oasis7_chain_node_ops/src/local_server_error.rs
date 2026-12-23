use std::fmt;

/// Failures shared by the local world and generated-world Viewer profiles.
#[derive(Debug)]
pub enum LocalServerError {
    WorldWriterLock(String),
    Other(String),
}

impl LocalServerError {
    /// Both writer profiles reserve exit 75 for lock acquisition failures.
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::WorldWriterLock(_) => 75,
            Self::Other(_) => 1,
        }
    }
}

impl fmt::Display for LocalServerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WorldWriterLock(reason) => write!(f, "world writer lock unavailable: {reason}"),
            Self::Other(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for LocalServerError {}

impl From<String> for LocalServerError {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

impl From<&str> for LocalServerError {
    fn from(message: &str) -> Self {
        Self::Other(message.to_owned())
    }
}
