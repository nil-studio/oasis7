//! dark: #10349. No World Service payload or writable entry point yet.
//! Each proof covers one branch of one policy and one exact participant receipt.
//! Admission, a device signature, and Owner consent are separate authorities.
use super::{ControlChangeV1, Fingerprint};
use crate::service_admission::SignedReadRequest;
use serde::{Deserialize, Serialize};

pub const OWNER_GRANT: &str = "participant_control_owner_grant_v1";
pub const OWNER_REVOKE: &str = "participant_control_owner_revoke_v1";
pub const DEVICE_ACCEPT: &str = "participant_control_device_accept_v1";
/// A trusted issuer must sign only after fresh authentication for this device,
/// the same account, and a successful admission check, never just a cookie.
pub const FRESH_ADMISSION: &str = "participant_control_fresh_admission_v1";

/// The device identity is the fingerprint of its exact Ed25519 public key.
pub fn device_fingerprint(key: &[u8; 32]) -> Fingerprint {
    blake3::derive_key("oasis7.participant.control.device.v1", key)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlIntentV1 {
    pub account_key: String,
    /// Commits to the original account, Agent, Owner key, and ownership generation.
    pub binding_digest: String,
    /// Commits to the current issuer, namespace instance, world and genesis.
    pub policy_digest: String,
    pub branch_id: String,
    pub reorg_epoch: u64,
    pub operation_id: String,
    pub expected_generation: u64,
    /// Short proof lifetime. A pre-authorization has a separate validity window.
    pub valid_from_tick: u64,
    pub valid_until_tick: u64,
    pub change: ControlChangeV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlProofV1 {
    /// Signed by the canonical Owner for Grant/Revoke or the target device
    /// for Handover. Consumption is not an independent external operation.
    pub signer: SignedReadRequest<ControlIntentV1>,
    /// Required exactly for Handover. The issuer signs the same complete intent
    /// under FRESH_ADMISSION, including the target key fingerprint, grant ID,
    /// activation window, handover ID and expected control generation.
    pub fresh_issuer_signature: Option<String>,
}
