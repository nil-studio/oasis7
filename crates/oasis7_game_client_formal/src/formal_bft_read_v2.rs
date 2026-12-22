//! Fixed-cut formal BFT light reader. It verifies a QC and projection proof;
//! it does not claim to re-execute the World or establish current/fresh state.
use crate::WorldServiceClientError;
use crate::formal_bft_read_common::{
    FormalBftClientCore, FormalBftLocalTrustPin, anchor_scope_matches, decode_bounded_cbor_hex,
    fmt_redacted_client_config, verify_projection_inclusion,
};
use oasis7_bft_protocol::v2::BftCommitCertificateV2;
use oasis7_client_api::world_service::{
    FORMAL_BFT_READ_PATH_V2, FormalBftReadRequestV2, FormalBftReadResponseV2,
    FormalBftReadTargetV2, MAX_FORMAL_BFT_CERTIFICATE_BYTES_V2,
    MAX_FORMAL_BFT_READ_RESPONSE_BYTES_V2, SignedReadRequest,
};
use oasis7_formal_bft::{
    BftProfileTargetV1, FormalBftExecutionCommitmentV1, VerifiedBftCommitCertificateV2,
    VerifiedBftHandoffTargetV1, verify_commit_certificate_token_v2, verify_formal_bft_handoff_v1,
};
use oasis7_formal_protocol::controlled_authority::formal::VerifiedFormalReadAnchorV1;
use serde::{Serialize, de::DeserializeOwned};
use std::time::Duration;

/// Network and local-authority settings for the explicit formal BFT endpoint.
/// The exact target is an operator pin and is never learned from a reply.
pub struct FormalBftReadClientConfigV2 {
    pub endpoint: String,
    pub trusted_service_public_key: String,
    pub read_private_key_hex: String,
    pub timeout: Duration,
    pub scope_id: String,
    pub exact_target: FormalBftReadTargetV2,
}

impl std::fmt::Debug for FormalBftReadClientConfigV2 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fmt_redacted_client_config(
            f,
            "FormalBftReadClientConfigV2",
            &self.endpoint,
            &self.scope_id,
            &self.exact_target,
        )
    }
}

/// Consumer trust is built from an already verified controlled H anchor and
/// a locally fixed exact H+1 block ID. No response can advance this cut.
#[derive(Clone)]
pub struct FormalBftReadVerifierV2 {
    handoff: VerifiedBftHandoffTargetV1,
    pin: FormalBftLocalTrustPin<FormalBftReadTargetV2>,
}

impl FormalBftReadVerifierV2 {
    pub fn new(
        anchor: VerifiedFormalReadAnchorV1,
        target: BftProfileTargetV1,
        exact_target: FormalBftReadTargetV2,
    ) -> Result<Self, String> {
        exact_target.validate().map_err(|error| error.to_string())?;
        let scope = target.scope();
        if !anchor_scope_matches(
            &anchor,
            (&scope.world_id, &scope.chain_id, &scope.genesis_hash),
        ) || exact_target.height
            != anchor
                .head()
                .record()
                .position
                .checked_add(1)
                .ok_or("formal BFT activation height overflow")?
        {
            return Err("formal BFT read target is not the exact H+1 cut".into());
        }
        let pin = FormalBftLocalTrustPin::from_verified_anchor(&anchor, exact_target)?;
        let handoff = verify_formal_bft_handoff_v1(&anchor, target)?;
        Ok(Self { handoff, pin })
    }

    pub fn handoff(&self) -> &VerifiedBftHandoffTargetV1 {
        &self.handoff
    }

    pub fn exact_target(&self) -> &FormalBftReadTargetV2 {
        &self.pin.exact_target
    }

    pub fn request(
        &self,
        scope_id: &str,
        nonce: [u8; 32],
    ) -> Result<FormalBftReadRequestV2, String> {
        let request = FormalBftReadRequestV2 {
            schema_version: 2,
            contract_version: 2,
            world: self.pin.world.clone(),
            scope_id: scope_id.to_owned(),
            observation_nonce: hex::encode(nonce),
            handoff_anchor: self.pin.handoff_anchor.clone(),
            target_config_digest: self.handoff.target_digest().to_owned(),
            activation_digest: self.handoff.activation_digest().to_owned(),
            exact_target: self.pin.exact_target.clone(),
        };
        request.validate().map_err(|error| error.to_string())?;
        Ok(request)
    }

    pub fn verify_response<T: Serialize>(
        &self,
        signed_request: &SignedReadRequest<FormalBftReadRequestV2>,
        response: FormalBftReadResponseV2<T>,
    ) -> Result<VerifiedFormalBftReadPageV2<T>, String> {
        crate::authority::verify_read_request(FORMAL_BFT_READ_PATH_V2, signed_request)?;
        let request = &signed_request.request;
        response
            .validate_structure(request)
            .map_err(|error| error.to_string())?;
        self.pin.verify_request(
            &request.world,
            &request.handoff_anchor,
            &request.exact_target,
            (&request.target_config_digest, &request.activation_digest),
            (
                self.handoff.target_digest(),
                self.handoff.activation_digest(),
            ),
        )?;

        let certificate_bytes = decode_bounded_cbor_hex(
            &response.certificate_cbor_hex,
            MAX_FORMAL_BFT_CERTIFICATE_BYTES_V2,
            "formal BFT certificate hex",
            "formal BFT certificate byte bound",
        )?;
        let certificate: BftCommitCertificateV2 =
            serde_cbor::from_slice(&certificate_bytes).map_err(|error| error.to_string())?;
        let canonical_certificate = oasis7_wasm_abi::encode_canonical_cbor(&certificate)
            .map_err(|error| error.to_string())?;
        if canonical_certificate != certificate_bytes {
            return Err("formal BFT certificate is not canonical CBOR".into());
        }
        certificate.validate_wire_bounds()?;
        let commitment_bytes = hex::decode(&response.execution_commitment_cbor_hex)
            .map_err(|error| format!("formal BFT commitment hex: {error}"))?;
        let commitment = FormalBftExecutionCommitmentV1::decode_canonical(&commitment_bytes)?;
        let block = &certificate.proposal.block;
        let schedule = self
            .handoff
            .initial_schedule_for_commitment(&commitment, block)?;
        let verified = verify_commit_certificate_token_v2(&schedule, &certificate)?;
        if verified.block_id() != self.pin.exact_target.block_id
            || block.height != self.pin.exact_target.height
            || response.head.execution_block_hash != block.execution_block_hash
            || response.head.state_root != block.state_root
            || response.head.post_manifest_hash != block.post_manifest_hash
            || response.head.projection_root != commitment.projection_root()
            || response.head.logical_tick != commitment.height()
        {
            return Err("formal BFT proof differs from exact pinned head".into());
        }
        verify_projection_inclusion(
            &request.scope_id,
            &signed_request.subject_public_key,
            &response.projection,
            &response.view,
            commitment.projection_root(),
        )?;
        Ok(VerifiedFormalBftReadPageV2 {
            request: request.clone(),
            response,
            certificate: verified,
            commitment,
        })
    }
}

/// A proof-checked fixed historical page. This is not an execution proof,
/// latest-head assertion, or current-readiness result.
pub struct VerifiedFormalBftReadPageV2<T> {
    request: FormalBftReadRequestV2,
    response: FormalBftReadResponseV2<T>,
    certificate: VerifiedBftCommitCertificateV2,
    commitment: FormalBftExecutionCommitmentV1,
}

impl<T> VerifiedFormalBftReadPageV2<T> {
    pub fn request(&self) -> &FormalBftReadRequestV2 {
        &self.request
    }
    pub fn response(&self) -> &FormalBftReadResponseV2<T> {
        &self.response
    }
    pub fn certificate(&self) -> &VerifiedBftCommitCertificateV2 {
        &self.certificate
    }
    pub fn commitment(&self) -> &FormalBftExecutionCommitmentV1 {
        &self.commitment
    }
    pub fn view(&self) -> &T {
        &self.response.view
    }
}

/// Authenticated transport and semantic verifier for the explicit V2 route.
pub struct FormalBftReadClientV2 {
    core: FormalBftClientCore,
    verifier: FormalBftReadVerifierV2,
}

impl FormalBftReadClientV2 {
    pub fn new(
        config: FormalBftReadClientConfigV2,
        anchor: VerifiedFormalReadAnchorV1,
        target: BftProfileTargetV1,
    ) -> Result<Self, WorldServiceClientError> {
        let verifier = FormalBftReadVerifierV2::new(anchor, target, config.exact_target)
            .map_err(WorldServiceClientError::Configuration)?;
        let core = FormalBftClientCore::new(
            FORMAL_BFT_READ_PATH_V2,
            MAX_FORMAL_BFT_READ_RESPONSE_BYTES_V2,
            verifier.pin.world.clone(),
            config.endpoint,
            config.trusted_service_public_key,
            config.read_private_key_hex,
            (config.scope_id, config.timeout),
        )?;
        Ok(Self { core, verifier })
    }

    pub fn read<T: Serialize + DeserializeOwned>(
        &self,
    ) -> Result<VerifiedFormalBftReadPageV2<T>, WorldServiceClientError> {
        self.core.read(
            FORMAL_BFT_READ_PATH_V2,
            |scope_id, nonce| self.verifier.request(scope_id, nonce),
            |signed, response| self.verifier.verify_response(signed, response),
        )
    }
}
