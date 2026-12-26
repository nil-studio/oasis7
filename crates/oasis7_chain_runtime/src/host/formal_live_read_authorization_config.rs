//! Operator-pinned ordinary controlled-v2 read dependencies. This constructs a
//! transport, not trusted evidence: every remote response still crosses the
//! existing V3 signature, history, protected-time and per-chunk lease gate.
use super::super::formal_live_service::full_sync_read_gate::{
    FullSyncV3ReadGateConfig, remote_evidence::RemoteFullSyncReadEvidenceSourceV3,
    validate_full_sync_read_mode_gate_pair,
};
use ed25519_dalek::SigningKey;
use oasis7_chain_live_services::formal_live_config::{
    FormalLiveReadAuthorizationV3, FormalLiveReadEvidenceMtlsV1, ValidatedFormalLiveConfigV1,
};
use oasis7_distfs::controlled_authority::formal::{
    InitialActivationTrustV1,
    full_sync_issuer::{VerifiedFullSyncIssuerPolicyV2, VerifiedFullSyncIssuerPolicyV3},
};
use std::{path::Path, sync::Arc};
use zeroize::Zeroizing;

trait FormalLiveReadEvidenceMtlsExt {
    fn build(&self, endpoint: &str) -> Result<RemoteFullSyncReadEvidenceSourceV3, String>;
}

pub(crate) trait FormalLiveReadAuthorizationExt {
    fn build(
        &self,
        trust: &InitialActivationTrustV1,
        provider: &SigningKey,
    ) -> Result<FullSyncV3ReadGateConfig, String>;
}

pub(crate) trait FormalLiveReadGateExt {
    fn build_full_sync_read_gate(
        &self,
        provider: &SigningKey,
    ) -> Result<Option<FullSyncV3ReadGateConfig>, String>;
}

impl FormalLiveReadEvidenceMtlsExt for FormalLiveReadEvidenceMtlsV1 {
    fn build(&self, endpoint: &str) -> Result<RemoteFullSyncReadEvidenceSourceV3, String> {
        const MAX_PEM_BYTES: u64 = 64 * 1024;
        let read_private = |path: &Path| -> Result<Vec<u8>, String> {
            if !path.is_absolute() {
                return Err("issuer mTLS credentials must use absolute paths".into());
            }
            super::super::world_initialization::read_private_owned_bounded(path, MAX_PEM_BYTES)
                .map_err(|_| {
                    "issuer mTLS requires a stable private owned PEM file within its size bound"
                        .into()
                })
        };
        let ca = read_private(&self.server_ca_file)?;
        let identity = Zeroizing::new(read_private(&self.client_identity_file)?);
        RemoteFullSyncReadEvidenceSourceV3::new_with_mtls(endpoint, &ca, &identity)
    }
}

impl FormalLiveReadAuthorizationExt for FormalLiveReadAuthorizationV3 {
    /// Bind to the already loaded trust and actual Node identity, never a
    /// second key path or an endpoint-provided replacement policy. Construction
    /// performs no RPC and does not assert that the deployment is qualified.
    fn build(
        &self,
        trust: &InitialActivationTrustV1,
        provider: &SigningKey,
    ) -> Result<FullSyncV3ReadGateConfig, String> {
        let v2 = VerifiedFullSyncIssuerPolicyV2::verify(&self.signed_v2_policy, trust)
            .map_err(|error| format!("verify configured full-sync V2 policy: {error}"))?;
        let v3 = VerifiedFullSyncIssuerPolicyV3::verify(&self.signed_v3_policy, trust, &v2)
            .map_err(|error| format!("verify configured full-sync V3 policy: {error}"))?;
        let source = match &self.evidence_mtls {
            Some(mtls) => mtls.build(&self.evidence_endpoint)?,
            None => RemoteFullSyncReadEvidenceSourceV3::new(&self.evidence_endpoint)?,
        }
        .with_provider_lease_requests(v2, v3, provider.clone())?;
        Ok(FullSyncV3ReadGateConfig {
            signed_v2_policy: self.signed_v2_policy.clone(),
            signed_v3_policy: self.signed_v3_policy.clone(),
            minimum_anchor: self.minimum_anchor.clone(),
            source: Arc::new(source),
        })
    }
}

impl FormalLiveReadGateExt for ValidatedFormalLiveConfigV1 {
    /// Assemble optional dependencies only after enforcing the configured mode.
    /// The runtime still validates the pair before creating its listener.
    fn build_full_sync_read_gate(
        &self,
        provider: &SigningKey,
    ) -> Result<Option<FullSyncV3ReadGateConfig>, String> {
        let configured = self.config.full_sync_read_authorization_v3.as_ref();
        validate_full_sync_read_mode_gate_pair(
            self.config.full_sync_provider_read_authorization,
            configured.is_some(),
        )?;
        configured
            .map(|config| config.build(&self.trust.initial_trust, provider))
            .transpose()
    }
}
