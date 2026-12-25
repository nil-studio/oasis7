//! Versioned finality-key possession material; it conveys no controller authority.
use super::GovernanceAuthorizationV1;
use super::finality_key_rotation_common::{
    checked_next_generation, decode_canonical_bounded, encode_domain_separated_signing_bytes,
    validate_outer_controller_context, validate_proof_shape,
    validate_rotation_boundary_and_context, validate_rotation_identities,
    validate_rotation_key_material,
};
use serde::{Deserialize, Serialize};

pub const BOOTSTRAP_FINALITY_SOURCE_DOMAIN_V1: &str =
    "oasis7.governance.bootstrap-finality-source.v1";

pub const BOOTSTRAP_FINALITY_KEY_ROTATION_MAX_BYTES_V1: usize = 16 * 1024;
pub const BOOTSTRAP_FINALITY_KEY_ROTATION_OLD_DOMAIN_V1: &str =
    "oasis7.governance.bootstrap-finality-key-rotation.old.v1";
pub const BOOTSTRAP_FINALITY_KEY_ROTATION_NEW_DOMAIN_V1: &str =
    "oasis7.governance.bootstrap-finality-key-rotation.new.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BootstrapFinalityKeyRotationRoleV1 {
    OldKeyAuthorization,
    NewKeyPossession,
}
impl BootstrapFinalityKeyRotationRoleV1 {
    pub fn domain(self) -> &'static str {
        match self {
            Self::OldKeyAuthorization => BOOTSTRAP_FINALITY_KEY_ROTATION_OLD_DOMAIN_V1,
            Self::NewKeyPossession => BOOTSTRAP_FINALITY_KEY_ROTATION_NEW_DOMAIN_V1,
        }
    }
}

/// The full unsigned controller context is part of both key proofs. Neither
/// proof nor controller signatures enter this body, avoiding a signing cycle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BootstrapFinalityKeyRotationBodyV1 {
    pub schema_version: u16,
    pub authorization: GovernanceAuthorizationV1,
    pub rotation_id: String,
    pub bootstrap_registry_digest_hex: String,
    pub bootstrap_public_key_hex: String,
    pub node_id: String,
    pub expected_generation: u64,
    pub old_public_key_hex: String,
    pub new_public_key_hex: String,
    pub decision_height: u64,
    pub activation_height: u64,
    pub target_epoch: u64,
}
impl BootstrapFinalityKeyRotationBodyV1 {
    /// Structural bounds only. Registry activity, key uniqueness, epoch mapping,
    /// controller threshold and actual parent ownership are verified by World.
    pub fn validate(&self) -> Result<(), String> {
        validate_rotation_boundary_and_context(
            self.schema_version,
            &self.authorization,
            self.expected_generation,
            self.decision_height,
            self.activation_height,
            self.target_epoch,
        )?;
        validate_rotation_identities(&[&self.rotation_id, &self.node_id])?;
        validate_rotation_key_material(
            &self.old_public_key_hex,
            &self.new_public_key_hex,
            &[
                &self.bootstrap_registry_digest_hex,
                &self.bootstrap_public_key_hex,
            ],
        )
    }
    pub fn next_generation(&self) -> Result<u64, String> {
        self.validate()?;
        checked_next_generation(self.expected_generation)
    }
    /// Compare every outer context field while excluding only its signatures.
    pub fn validate_authorization(&self, outer: &GovernanceAuthorizationV1) -> Result<(), String> {
        self.validate()?;
        validate_outer_controller_context(&self.authorization, outer)
    }
    /// u64be domain length || domain || u64be canonical typed-CBOR length || CBOR.
    /// The role is selected by trusted code and independently domain-separated.
    pub fn signing_bytes(
        &self,
        role: BootstrapFinalityKeyRotationRoleV1,
    ) -> Result<Vec<u8>, String> {
        self.validate()?;
        encode_domain_separated_signing_bytes(
            self,
            role.domain(),
            BOOTSTRAP_FINALITY_KEY_ROTATION_MAX_BYTES_V1,
        )
    }
    /// Provider callers must bound the original body before decoding it.
    /// Re-encoding rejects trailing bytes and alternate integer/map encodings.
    pub fn decode_canonical(bytes: &[u8]) -> Result<Self, String> {
        decode_canonical_bounded(
            bytes,
            BOOTSTRAP_FINALITY_KEY_ROTATION_MAX_BYTES_V1,
            Self::validate,
        )
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BootstrapFinalityKeyRotationProofV1 {
    pub schema_version: u16,
    pub role: BootstrapFinalityKeyRotationRoleV1,
    pub signature_hex: String,
}
impl BootstrapFinalityKeyRotationProofV1 {
    /// Shape validation never substitutes for verifying the role's exact key.
    pub fn validate_for(
        &self,
        body: &BootstrapFinalityKeyRotationBodyV1,
        expected_role: BootstrapFinalityKeyRotationRoleV1,
    ) -> Result<(), String> {
        body.validate()?;
        validate_proof_shape(
            self.schema_version,
            self.role,
            expected_role,
            &self.signature_hex,
        )
    }
}

#[cfg(test)]
#[path = "bootstrap_finality_key_rotation_tests.rs"]
mod tests;
