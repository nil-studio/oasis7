//! Pure zero-I/O memory correction wire/archive DTO shared across host archives and Harness stores.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryCorrectionV1 {
    pub correction_id: String,
    pub agent_id: String,
    pub agent_session_id: String,
    pub scope: String,
    pub target_memory_id: String,
    pub expected_revision: u64,
    pub replacement_summary: String,
    pub status: String,
    pub reason: String,
    pub memory_revision: u64,
    pub earliest_decision_request_id: Option<String>,
    pub earliest_request_digest: Option<String>,
    #[serde(default)]
    pub active_decision_request_id: Option<String>,
    #[serde(default)]
    pub active_request_digest: Option<String>,
    #[serde(default)]
    pub committed_decision_request_id: Option<String>,
    #[serde(default)]
    pub committed_request_digest: Option<String>,
    pub runtime_receipt_id: Option<String>,
    pub action_id: Option<String>,
}
