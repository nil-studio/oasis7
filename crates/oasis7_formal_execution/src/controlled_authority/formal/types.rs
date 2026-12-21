use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FormalError {
    Invalid(String),
    /// A qualified historical cut or its retained closure is unavailable.
    HistoryUnavailable(String),
    Io(String),
    Conflict(String),
    Rollback(String),
    FencingUnproven,
    IssuerUnproven,
}
impl std::fmt::Display for FormalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for FormalError {}
