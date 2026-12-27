use crate::types::ProposalId;
use serde::{Deserialize, Serialize};

/// Immutable rollback disposition for new admissions of one exact artifact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleAdmissionFreeze {
    pub module_id: String,
    pub module_version: String,
    pub wasm_hash: String,
    pub rollback_proposal_id: ProposalId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_release_request_id: Option<u64>,
    pub reason: String,
}

impl ModuleAdmissionFreeze {
    pub fn key(module_id: &str, version: &str, wasm_hash: &str) -> String {
        serde_json::to_string(&(module_id, version, wasm_hash))
            .expect("string tuple serialization is infallible")
    }
}
