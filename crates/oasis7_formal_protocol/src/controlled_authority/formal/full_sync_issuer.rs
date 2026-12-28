//! Versioned full-sync grant management decisions.
//!
//! This module defines a deterministic, root-authorized management ledger and
//! the contract a separately protected witness must implement. It does not
//! authorize a provider to serve data, and no production witness implementation
//! is implied by the protocol types below.
use super::{
    FormalError, FormalWorldIdentityV1, InitialActivationTrustV1,
    issuer::{canonical, invalid, verify},
};
use ed25519_dalek::{Signer, SigningKey};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const POLICY_DOMAIN: &str = "oasis7.formal.full-sync-issuer.policy.v2";
const ACTIVATION_TRUST_DOMAIN: &str = "oasis7.formal.full-sync-issuer.activation-trust.v2";
const COMMAND_DOMAIN: &str = "oasis7.formal.full-sync-issuer.command.v2";
const QUERY_DOMAIN: &str = "oasis7.formal.full-sync-issuer.query.v2";
const OBSERVATION_DOMAIN: &str = "oasis7.formal.full-sync-issuer.observation.v2";
const RECEIPT_DOMAIN: &str = "oasis7.formal.full-sync-issuer.receipt.v2";
const POLICY_DIGEST_DOMAIN: &str = "oasis7.formal.full-sync-issuer.policy-digest.v2";
const SCOPE_DOMAIN: &str = "oasis7.formal.full-sync-issuer.scope.v2";
const STATE_DOMAIN: &str = "oasis7.formal.full-sync-issuer.state.v2";
const GENESIS_DOMAIN: &str = "oasis7.formal.full-sync-issuer.genesis.v2";
const LOG_LINK_DOMAIN: &str = "oasis7.formal.full-sync-issuer.log-link.v2";
const RECORD_DIGEST_DOMAIN: &str = "oasis7.formal.full-sync-issuer.record.v2";
const STORED_ENTRY_DOMAIN: &str = "oasis7.formal.full-sync-issuer.stored-entry.v2";
const MAX_ENTRY_BYTES: usize = 256 * 1024;
const MAX_STORED_ENTRY_BYTES: usize = 512 * 1024;
const MAX_RECEIPT_RESERVE_BYTES: usize = 64 * 1024;
const MAX_LEDGER_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_FULL_SYNC_ISSUER_LEDGER_RECORDS_V2: usize = 1_024;
const MAX_LEDGER_RECORDS: usize = MAX_FULL_SYNC_ISSUER_LEDGER_RECORDS_V2;
const MAX_TARGETS: usize = 1_024;
const MAX_GRANT_MILLIS: u64 = 30 * 24 * 60 * 60 * 1000;

/// Purpose discriminator shared by V2/V3 DTOs. V2 admits only its original two roles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum FullSyncReadRoleV2 {
    StateSync,
    FullReadOnly,
    /// Explicit V3 issuer purpose; never a legacy node-read grant.
    BftPendingCandidateV1,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FullSyncIssuerPolicyBodyV2 {
    pub schema_version: u32,
    pub root_public_key: String,
    pub activation_trust_digest: String,
    pub world: FormalWorldIdentityV1,
    pub authority_epoch: u64,
    pub allowed_roles: Vec<FullSyncReadRoleV2>,
    pub management_public_key: String,
    pub issuer_public_key: String,
    pub witness_public_key: String,
    pub signer_generation: u64,
}

impl FullSyncIssuerPolicyBodyV2 {
    fn validate(&self) -> Result<(), FormalError> {
        self.world.validate()?;
        if self.schema_version != 2 || self.authority_epoch == 0 || self.signer_generation == 0 {
            return Err(invalid("full-sync issuer policy version/epoch/generation"));
        }
        for key in [
            &self.root_public_key,
            &self.management_public_key,
            &self.issuer_public_key,
            &self.witness_public_key,
        ] {
            canonical::<32>(key)?;
        }
        canonical::<32>(&self.activation_trust_digest)?;
        let distinct: BTreeSet<&String> = [
            &self.root_public_key,
            &self.management_public_key,
            &self.issuer_public_key,
            &self.witness_public_key,
        ]
        .into_iter()
        .collect();
        if distinct.len() != 4 {
            return Err(invalid(
                "full-sync root, manager, issuer and witness keys must be distinct",
            ));
        }
        if self.allowed_roles.is_empty()
            || self.allowed_roles.len() > 2
            || self
                .allowed_roles
                .contains(&FullSyncReadRoleV2::BftPendingCandidateV1)
            || self.allowed_roles.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Err(invalid(
                "full-sync issuer roles must be sorted unique and nonempty",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignedFullSyncIssuerPolicyV2 {
    pub body: FullSyncIssuerPolicyBodyV2,
    pub signature_hex: String,
}

impl SignedFullSyncIssuerPolicyV2 {
    pub fn sign(body: FullSyncIssuerPolicyBodyV2, key: &SigningKey) -> Result<Self, FormalError> {
        body.validate()?;
        if body.root_public_key != hex::encode(key.verifying_key().as_bytes()) {
            return Err(invalid("full-sync policy root signer mismatch"));
        }
        let signature_hex = hex::encode(
            key.sign(&encode(POLICY_DOMAIN, &body, MAX_ENTRY_BYTES)?)
                .to_bytes(),
        );
        Ok(Self {
            body,
            signature_hex,
        })
    }
}

/// A root-verified policy. Construction requires deployment-supplied trust;
/// the policy envelope cannot nominate its own root.
#[derive(Debug, Clone)]
pub struct VerifiedFullSyncIssuerPolicyV2 {
    pub(super) signed: SignedFullSyncIssuerPolicyV2,
    pub(super) trust: InitialActivationTrustV1,
    pub(super) policy_digest: String,
    pub(super) scope_digest: String,
}

impl VerifiedFullSyncIssuerPolicyV2 {
    pub fn verify(
        signed: &SignedFullSyncIssuerPolicyV2,
        trust: &InitialActivationTrustV1,
    ) -> Result<Self, FormalError> {
        signed.body.validate()?;
        validate_activation_trust(trust)?;
        if signed.body.root_public_key != trust.issuer_public_key
            || signed.body.world != trust.world
            || signed.body.activation_trust_digest
                != digest(ACTIVATION_TRUST_DOMAIN, trust, MAX_ENTRY_BYTES)?
        {
            return Err(invalid(
                "full-sync policy does not match external root/world trust",
            ));
        }
        verify(
            POLICY_DOMAIN,
            &signed.body,
            &signed.signature_hex,
            &trust.issuer_public_key,
        )?;
        let policy_digest = digest(POLICY_DIGEST_DOMAIN, &signed.body, MAX_ENTRY_BYTES)?;
        let scope_digest = scope_digest(&signed.body)?;
        Ok(Self {
            signed: signed.clone(),
            trust: trust.clone(),
            policy_digest,
            scope_digest,
        })
    }

    pub fn signed(&self) -> &SignedFullSyncIssuerPolicyV2 {
        &self.signed
    }
    pub fn body(&self) -> &FullSyncIssuerPolicyBodyV2 {
        &self.signed.body
    }
    pub fn policy_digest(&self) -> &str {
        &self.policy_digest
    }
    pub fn scope_digest(&self) -> &str {
        &self.scope_digest
    }
    pub fn trust(&self) -> &InitialActivationTrustV1 {
        &self.trust
    }
}

/// Digest the complete deployment-supplied root trust object for policy
/// construction. This does not derive or replace the external trust input.
pub fn full_sync_activation_trust_digest_v2(
    trust: &InitialActivationTrustV1,
) -> Result<String, FormalError> {
    validate_activation_trust(trust)?;
    digest(ACTIVATION_TRUST_DOMAIN, trust, MAX_ENTRY_BYTES)
}

fn validate_activation_trust(trust: &InitialActivationTrustV1) -> Result<(), FormalError> {
    trust.world.validate()?;
    for value in [
        &trust.issuer_public_key,
        &trust.initial_state_root,
        &trust.governing_manifest_digest,
        &trust.recovery_policy_digest,
    ] {
        canonical::<32>(value)?;
    }
    Ok(())
}

/// Immutable issuer-key generation transition, carried in the same CAS record
/// as the first decision made under the new root-signed policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FullSyncIssuerPolicyTransitionV2 {
    pub previous_policy_digest: String,
    pub previous_signer_generation: u64,
    pub new_policy_digest: String,
    pub new_signer_generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FullSyncIssuerTargetV2 {
    pub node_public_key: String,
    pub role: FullSyncReadRoleV2,
}

impl FullSyncIssuerTargetV2 {
    fn validate(&self) -> Result<(), FormalError> {
        canonical::<32>(&self.node_public_key).map(|_| ())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum FullSyncIssuerOperationV2 {
    Issue {
        not_before_unix_ms: u64,
        expires_unix_ms: u64,
    },
    Replace {
        not_before_unix_ms: u64,
        expires_unix_ms: u64,
    },
    Revoke,
}

impl FullSyncIssuerOperationV2 {
    fn validate(&self) -> Result<(), FormalError> {
        let times = match self {
            Self::Issue {
                not_before_unix_ms,
                expires_unix_ms,
            }
            | Self::Replace {
                not_before_unix_ms,
                expires_unix_ms,
            } => Some((*not_before_unix_ms, *expires_unix_ms)),
            Self::Revoke => None,
        };
        if let Some((not_before, expires)) = times {
            let duration = expires
                .checked_sub(not_before)
                .ok_or_else(|| invalid("full-sync grant expiry precedes not-before"))?;
            if duration == 0 || duration > MAX_GRANT_MILLIS {
                return Err(invalid("full-sync grant duration bound"));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FullSyncIssuerAnchorV2 {
    pub schema_version: u32,
    pub revision: u64,
    pub scope_digest: String,
    pub log_digest: String,
    pub state_digest: String,
    pub policy_digest: Option<String>,
    pub signer_generation: u64,
}

impl FullSyncIssuerAnchorV2 {
    pub fn validate(&self) -> Result<(), FormalError> {
        if self.schema_version != 2 {
            return Err(invalid("full-sync issuer anchor version"));
        }
        for value in [&self.scope_digest, &self.log_digest, &self.state_digest] {
            canonical::<32>(value)?;
        }
        if let Some(digest) = &self.policy_digest {
            canonical::<32>(digest)?;
        }
        if (self.revision == 0) != self.policy_digest.is_none()
            || (self.revision == 0) != (self.signer_generation == 0)
        {
            return Err(invalid("full-sync issuer anchor genesis policy/generation"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FullSyncIssuerCommandBodyV2 {
    pub schema_version: u32,
    pub world: FormalWorldIdentityV1,
    pub authority_epoch: u64,
    pub scope_digest: String,
    pub policy_digest: String,
    pub signer_generation: u64,
    pub transition: Option<FullSyncIssuerPolicyTransitionV2>,
    pub target: FullSyncIssuerTargetV2,
    pub operation: FullSyncIssuerOperationV2,
    pub expected_head: FullSyncIssuerAnchorV2,
    /// Zero denotes a target not yet present in the log.
    pub expected_target_generation: u64,
    /// Caller-generated unpredictable 256-bit idempotency identity.
    pub request_id: String,
    /// Stable manager anti-replay nonce. Retries keep the same signed command.
    pub command_nonce: String,
}

impl FullSyncIssuerCommandBodyV2 {
    fn validate(&self) -> Result<(), FormalError> {
        if self.target.role == FullSyncReadRoleV2::BftPendingCandidateV1 {
            return Err(invalid("V2 issuer does not authorize pending candidates"));
        }
        self.world.validate()?;
        self.target.validate()?;
        self.expected_head.validate()?;
        for value in [
            &self.scope_digest,
            &self.policy_digest,
            &self.request_id,
            &self.command_nonce,
        ] {
            canonical::<32>(value)?;
        }
        if self.schema_version != 2
            || self.authority_epoch == 0
            || self.signer_generation == 0
            || self.request_id.bytes().all(|byte| byte == b'0')
            || self.command_nonce.bytes().all(|byte| byte == b'0')
        {
            return Err(invalid("full-sync management command identity/version"));
        }
        if let Some(transition) = &self.transition {
            canonical::<32>(&transition.previous_policy_digest)?;
            canonical::<32>(&transition.new_policy_digest)?;
            if transition.previous_signer_generation == 0 || transition.new_signer_generation == 0 {
                return Err(invalid("full-sync policy transition generation"));
            }
        }
        self.operation.validate()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignedFullSyncIssuerCommandV2 {
    pub body: FullSyncIssuerCommandBodyV2,
    pub signature_hex: String,
}

impl SignedFullSyncIssuerCommandV2 {
    pub fn sign(body: FullSyncIssuerCommandBodyV2, key: &SigningKey) -> Result<Self, FormalError> {
        body.validate()?;
        let signature_hex = hex::encode(
            key.sign(&encode(COMMAND_DOMAIN, &body, MAX_ENTRY_BYTES)?)
                .to_bytes(),
        );
        Ok(Self {
            body,
            signature_hex,
        })
    }

    pub fn verify(&self, policy: &VerifiedFullSyncIssuerPolicyV2) -> Result<(), FormalError> {
        self.body.validate()?;
        if self.body.world != policy.body().world
            || self.body.authority_epoch != policy.body().authority_epoch
            || self.body.scope_digest != policy.scope_digest
            || self.body.policy_digest != policy.policy_digest
            || self.body.signer_generation != policy.body().signer_generation
        {
            return Err(invalid("full-sync command policy/scope binding"));
        }
        verify(
            COMMAND_DOMAIN,
            &self.body,
            &self.signature_hex,
            &policy.body().management_public_key,
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FullSyncIssuerTargetStateV2 {
    pub target: FullSyncIssuerTargetV2,
    pub generation: u64,
    pub active: bool,
    pub not_before_unix_ms: Option<u64>,
    pub expires_unix_ms: Option<u64>,
}

impl FullSyncIssuerTargetStateV2 {
    fn validate(&self) -> Result<(), FormalError> {
        self.target.validate()?;
        if self.generation == 0 {
            return Err(invalid("full-sync target state generation"));
        }
        match (self.active, self.not_before_unix_ms, self.expires_unix_ms) {
            (true, Some(not_before), Some(expires)) => FullSyncIssuerOperationV2::Issue {
                not_before_unix_ms: not_before,
                expires_unix_ms: expires,
            }
            .validate(),
            (false, None, None) => Ok(()),
            _ => Err(invalid("full-sync target active grant fields")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FullSyncIssuerRecordV2 {
    pub schema_version: u32,
    pub policy: SignedFullSyncIssuerPolicyV2,
    pub command: SignedFullSyncIssuerCommandV2,
    pub resulting_target_state: FullSyncIssuerTargetStateV2,
    pub previous_anchor: FullSyncIssuerAnchorV2,
    pub next_anchor: FullSyncIssuerAnchorV2,
}

impl FullSyncIssuerRecordV2 {
    pub fn digest(&self) -> Result<String, FormalError> {
        digest(RECORD_DIGEST_DOMAIN, self, MAX_ENTRY_BYTES)
    }
}

#[path = "full_sync_issuer_state.rs"]
mod state;
pub use state::*;

fn scope_digest(policy: &FullSyncIssuerPolicyBodyV2) -> Result<String, FormalError> {
    digest(
        SCOPE_DOMAIN,
        &(
            &policy.root_public_key,
            &policy.world,
            policy.authority_epoch,
            &policy.witness_public_key,
            &policy.activation_trust_digest,
        ),
        MAX_ENTRY_BYTES,
    )
}

fn command_digest(command: &SignedFullSyncIssuerCommandV2) -> Result<String, FormalError> {
    digest(
        "oasis7.formal.full-sync-issuer.signed-command.v2",
        command,
        MAX_ENTRY_BYTES,
    )
}

fn encode<T: Serialize>(domain: &str, value: &T, max_bytes: usize) -> Result<Vec<u8>, FormalError> {
    let serialized = serde_cbor::to_vec(value).map_err(|error| invalid(error.to_string()))?;
    let mut output = Vec::with_capacity(domain.len() + 8 + serialized.len());
    output.extend((domain.len() as u64).to_be_bytes());
    output.extend(domain.as_bytes());
    output.extend(serialized);
    if output.len() > max_bytes {
        return Err(invalid("full-sync issuer encoded material byte bound"));
    }
    Ok(output)
}

fn digest<T: Serialize>(domain: &str, value: &T, max_bytes: usize) -> Result<String, FormalError> {
    Ok(blake3::hash(&encode(domain, value, max_bytes)?)
        .to_hex()
        .to_string())
}

#[path = "full_sync_issuer_witness.rs"]
mod witness;
pub use witness::*;

#[path = "full_sync_issuer_v3/mod.rs"]
pub mod v3;
pub use v3::*;

#[cfg(test)]
#[path = "full_sync_issuer_tests.rs"]
mod tests;
