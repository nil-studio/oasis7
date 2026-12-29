//! Pure deterministic formal read proof traits, verifiers, and capability views without HTTP transport.
pub use oasis7_client_api::world_service as authority;

/// Process-local identity of an explicitly configured reader. It is neither
/// serializable nor a world/commit proof, and cannot be constructed from wire data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadAuthorityId(pub(crate) String);

impl ReadAuthorityId {
    /// Stable local cache partition only. This digest cannot bind or authenticate
    /// a view and must never be treated as a serialized authority credential.
    pub fn cache_partition_key(&self) -> &str {
        &self.0
    }
}

/// Verification-backed configuration inputs that establish a local reader's
/// `ReadAuthorityId`. Views can bind an authority only when verified against
/// these exact signer, service-trust, world/scope, and formal-pin parameters.
pub struct ConfiguredReadAuthority<'a> {
    pub endpoint: &'a str,
    pub trusted_service_public_key: &'a str,
    pub expected_world: &'a authority::WorldIdentity,
    pub scope_id: &'a str,
    pub read_private_key_hex: &'a str,
    pub evidence_policy: crate::verified_world_view::ReadEvidencePolicy,
    pub formal_trust: Option<(
        &'a oasis7_formal_protocol::controlled_authority::formal::InitialActivationTrustV1,
        &'a oasis7_formal_protocol::controlled_authority::formal::VerifiedFormalReadAnchorV1,
        &'a str,
    )>,
}

impl<'a> ConfiguredReadAuthority<'a> {
    pub fn base_identity(
        endpoint: &str,
        trusted_service_public_key: &str,
        expected_world: &authority::WorldIdentity,
        scope_id: &str,
        read_private_key_hex: &str,
    ) -> Result<String, String> {
        authority::request_digest(
            "local-read-authority",
            &(
                &endpoint,
                &trusted_service_public_key,
                expected_world,
                &scope_id,
                &read_private_key_hex,
            ),
        )
    }

    pub fn base_authority(
        endpoint: &str,
        trusted_service_public_key: &str,
        expected_world: &authority::WorldIdentity,
        scope_id: &str,
        read_private_key_hex: &str,
    ) -> Result<ReadAuthorityId, String> {
        Self::base_identity(
            endpoint,
            trusted_service_public_key,
            expected_world,
            scope_id,
            read_private_key_hex,
        )
        .map(ReadAuthorityId)
    }

    pub fn read_authority_identity(&self) -> Result<String, String> {
        let identity = Self::base_identity(
            self.endpoint,
            self.trusted_service_public_key,
            self.expected_world,
            self.scope_id,
            self.read_private_key_hex,
        )?;
        if let Some((trust, _anchor, configured_pin)) = self.formal_trust {
            let formal =
                authority::request_digest("formal-read-local-trust-v1", &(trust, configured_pin))?;
            return authority::request_digest("local-formal-read-authority", &(identity, formal));
        }
        if self.evidence_policy == crate::verified_world_view::ReadEvidencePolicy::Ordinary {
            Ok(identity)
        } else {
            authority::request_digest(
                "local-read-evidence-policy",
                &(identity, self.evidence_policy),
            )
        }
    }

    pub fn read_authority(&self) -> Result<ReadAuthorityId, String> {
        self.read_authority_identity().map(ReadAuthorityId)
    }
}

pub mod formal_business;
pub mod formal_read;
pub mod membership;
pub mod read_projection;
pub mod verified_world_view;
pub mod world_service_profile;

pub mod world_service_client {
    pub use crate::world_service_profile::*;
}
