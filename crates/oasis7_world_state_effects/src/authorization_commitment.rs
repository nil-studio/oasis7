//! Pure authorization root commitment view and digest helpers (`WorldState`-free).

use std::collections::BTreeMap;

use oasis7_wasm_abi::canonical_hash;
use oasis7_world_state_control::error::WorldError;
use oasis7_world_state_records::capability_authorization::{
    CapabilityAuthorizationAuditReceipt, CapabilityAuthorizationNonceRecord,
    CapabilityBudgetAccount, CapabilityEffectReceiptLink, CapabilityInvocationContext,
    CapabilityRevocationState,
};
use serde::{Deserialize, Serialize};

/// 32-byte deterministic commitment digest.
pub type Digest32 = [u8; 32];

/// Fixed world format & recovery profile for local commitment verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorldCommitmentRecoveryProfile {
    /// Legacy ordinary Runtime checkpoint (`v1` compatibility view: business + authorization roots).
    OrdinaryRuntimeSnapshotV1,
    /// Versioned ordinary Runtime checkpoint (`v2` envelope: business + authorization + governance + J1/J2 control).
    OrdinaryRuntimeSnapshotV2,
    /// IWS incremental world state (`#5209`) `RootSetV1` local recovery binding without full `World` materialization.
    IncrementalRootSetBindingV2,
}

/// Decode a 64-character hex SHA-256 digest into its exact 32-byte representation.
pub fn digest32_from_hex(hex_str: &str) -> Result<Digest32, WorldError> {
    let trimmed = hex_str.trim();
    if trimmed.len() != 64 {
        return Err(WorldError::DistributedValidationFailed {
            reason: format!(
                "invalid Digest32 hex length: expected 64 hex chars, found {}",
                trimmed.len()
            ),
        });
    }
    let bytes = hex::decode(trimmed).map_err(|err| WorldError::DistributedValidationFailed {
        reason: format!("invalid Digest32 hex encoding: {err}"),
    })?;
    bytes
        .try_into()
        .map_err(|_| WorldError::DistributedValidationFailed {
            reason: "invalid Digest32 byte length".to_string(),
        })
}

/// Encode a 32-byte commitment digest as lowercase 64-character hex.
pub fn digest32_to_hex(digest: &Digest32) -> String {
    hex::encode(digest)
}

/// Borrowed view of durable capability authorization state matching `CapabilityAuthorizationRootBody`.
#[derive(Serialize)]
pub struct AuthorizationRootCommitmentView<'a> {
    pub grants: &'a BTreeMap<String, serde_json::Value>,
    pub revocation: &'a CapabilityRevocationState,
    pub invocation_contexts: &'a BTreeMap<String, CapabilityInvocationContext>,
    pub budget_accounts: &'a BTreeMap<String, CapabilityBudgetAccount>,
    pub nonce_records: &'a BTreeMap<String, CapabilityAuthorizationNonceRecord>,
    pub receipts: &'a BTreeMap<String, CapabilityAuthorizationAuditReceipt>,
    pub effect_receipt_links: &'a BTreeMap<String, CapabilityEffectReceiptLink>,
}

/// Compute the canonical authorization root hex string, excluding `revocation.world_service_results`.
pub fn compute_authorization_root_hex(
    view: &AuthorizationRootCommitmentView<'_>,
) -> Result<String, WorldError> {
    if let Some(index) = &view.revocation.task_terminals_v2 {
        index
            .validate()
            .map_err(|reason| WorldError::CapabilityAuthorizationDenied { reason })?;
    }
    let mut authority = view.revocation.clone();
    authority.world_service_results.clear();
    let stripped = AuthorizationRootCommitmentView {
        grants: view.grants,
        revocation: &authority,
        invocation_contexts: view.invocation_contexts,
        budget_accounts: view.budget_accounts,
        nonce_records: view.nonce_records,
        receipts: view.receipts,
        effect_receipt_links: view.effect_receipt_links,
    };
    canonical_hash(&stripped).map_err(|error| WorldError::CapabilityAuthorizationDenied {
        reason: format!("authorization root: {error}"),
    })
}

/// Compute the 32-byte `authorization_root` directly from a borrowed `AuthorizationRootCommitmentView`.
pub fn compute_authorization_root_digest32(
    view: &AuthorizationRootCommitmentView<'_>,
) -> Result<Digest32, WorldError> {
    let hex_root = compute_authorization_root_hex(view)?;
    digest32_from_hex(&hex_root)
}
