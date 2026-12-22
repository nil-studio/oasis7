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

/// A manual start has its own signing domain. Neither a handover nor a
/// standalone Consume proof authorizes a factory operation.
pub const DEVICE_PRODUCTION: &str = "participant_control_device_production_v1";

/// Signed together with the exact control generation, grant, device, task,
/// batch count, operation ID and short validity window in control.change
/// and its envelope. Only Consume is valid here. No arbitrary action payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProductionIntentV1 {
    pub control: ControlIntentV1,
    pub agent_id: String,
    pub factory_id: String,
    pub recipe_id: String,
    /// Complete current task, including the active goal and executor fence.
    pub task_fence_digest: Fingerprint,
    /// The exact proposed RecipeStarted event, including job, material
    /// ledgers, quantities, energy, prices and delivery time.
    pub quote_digest: Fingerprint,
}

pub type ProductionProofV1 = SignedReadRequest<ProductionIntentV1>;

/// Read only. Sign a ProductionIntentV1 under this separate domain with an
/// all-zero quote_digest. To confirm, replace it with the returned commitment
/// and sign the complete operation again under DEVICE_PRODUCTION.
pub const DEVICE_PRODUCTION_QUOTE: &str = "participant_control_device_production_quote_v1";
