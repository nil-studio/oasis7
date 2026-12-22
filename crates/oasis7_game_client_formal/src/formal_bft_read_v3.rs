//! Fixed-cut formal BFT light reader. It verifies the complete prefix and projection proof;
//! it does not claim to re-execute the World or establish current/fresh state.
use crate::WorldServiceClientError;
use crate::formal_bft_read_common::{
    FormalBftClientCore, FormalBftLocalTrustPin, decode_bounded_cbor_hex,
    ensure_bounded_prefix_target, fmt_redacted_client_config, verify_projection_inclusion,
};
use oasis7_client_api::world_service::{
    FORMAL_BFT_READ_PATH_V3, FormalBftReadRequestV3, FormalBftReadResponseV3,
    FormalBftReadTargetV3, MAX_FORMAL_BFT_PREFIX_BYTES_V3, MAX_FORMAL_BFT_PREFIX_HEIGHTS_V3,
    MAX_FORMAL_BFT_READ_RESPONSE_BYTES_V3, SignedReadRequest,
};
use oasis7_formal_bft::{
    BftProfileTargetV1, FormalBftCertifiedPrefixV1, FormalBftExecutionCommitmentV1,
    VerifiedBftCommitCertificateV2, VerifiedBftHandoffTargetV1, VerifiedFormalBftPrefixV1,
    verify_formal_bft_handoff_v1,
};
use oasis7_formal_protocol::controlled_authority::formal::VerifiedFormalReadAnchorV1;
use serde::{Serialize, de::DeserializeOwned};
use std::time::Duration;

const _: [(); MAX_FORMAL_BFT_PREFIX_BYTES_V3] =
    [(); oasis7_formal_bft::BFT_FORMAL_PREFIX_MAX_BYTES_V1];
const _: [(); MAX_FORMAL_BFT_PREFIX_HEIGHTS_V3 as usize] =
    [(); oasis7_formal_bft::BFT_FORMAL_PREFIX_MAX_HEIGHTS_V1];

/// Network and local-authority settings for the explicit formal BFT endpoint.
/// The exact target is an operator pin and is never learned from a reply.
pub struct FormalBftReadClientConfigV3 {
    pub endpoint: String,
    pub trusted_service_public_key: String,
    pub read_private_key_hex: String,
    pub timeout: Duration,
    pub scope_id: String,
    pub exact_target: FormalBftReadTargetV3,
}

impl std::fmt::Debug for FormalBftReadClientConfigV3 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fmt_redacted_client_config(
            f,
            "FormalBftReadClientConfigV3",
            &self.endpoint,
            &self.scope_id,
            &self.exact_target,
        )
    }
}

/// Consumer trust is built from an already verified controlled H anchor and
/// a locally fixed exact H-to-tip block ID. No response can advance this cut.
#[derive(Clone)]
pub struct FormalBftReadVerifierV3 {
    handoff: VerifiedBftHandoffTargetV1,
    pin: FormalBftLocalTrustPin<FormalBftReadTargetV3>,
}

impl FormalBftReadVerifierV3 {
    pub fn new(
        anchor: VerifiedFormalReadAnchorV1,
        target: BftProfileTargetV1,
        exact_target: FormalBftReadTargetV3,
    ) -> Result<Self, String> {
        exact_target.validate().map_err(|error| error.to_string())?;
        let scope = target.scope();
        ensure_bounded_prefix_target(
            &anchor,
            (&scope.world_id, &scope.chain_id, &scope.genesis_hash),
            exact_target.height,
            MAX_FORMAL_BFT_PREFIX_HEIGHTS_V3,
        )?;
        let pin = FormalBftLocalTrustPin::from_verified_anchor(&anchor, exact_target)?;
        let handoff = verify_formal_bft_handoff_v1(&anchor, target)?;
        Ok(Self { handoff, pin })
    }

    pub fn handoff(&self) -> &VerifiedBftHandoffTargetV1 {
        &self.handoff
    }

    pub fn exact_target(&self) -> &FormalBftReadTargetV3 {
        &self.pin.exact_target
    }

    pub fn request(
        &self,
        scope_id: &str,
        nonce: [u8; 32],
    ) -> Result<FormalBftReadRequestV3, String> {
        let request = FormalBftReadRequestV3 {
            schema_version: 3,
            contract_version: 3,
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
        signed_request: &SignedReadRequest<FormalBftReadRequestV3>,
        response: FormalBftReadResponseV3<T>,
    ) -> Result<VerifiedFormalBftReadPageV3<T>, String> {
        crate::authority::verify_read_request(FORMAL_BFT_READ_PATH_V3, signed_request)?;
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

        let prefix_bytes = decode_bounded_cbor_hex(
            &response.certified_prefix_cbor_hex,
            MAX_FORMAL_BFT_PREFIX_BYTES_V3,
            "formal BFT prefix hex",
            "formal BFT prefix byte bound",
        )?;
        let prefix = FormalBftCertifiedPrefixV1::decode_canonical(&prefix_bytes)?;
        if prefix
            .entries
            .iter()
            .any(|entry| entry.certificate.proposal.block.actions_cbor != [0x80])
        {
            return Err(
                "action-bearing BFT blocks require a private-input-safe light proof version".into(),
            );
        }
        let verified = prefix.verify(&self.handoff)?;
        let block = verified.certificate().block();
        let commitment = verified.commitment();
        if verified.certificate().block_id() != self.pin.exact_target.block_id
            || block.height != self.pin.exact_target.height
            || response.head.execution_block_hash != block.execution_block_hash
            || response.head.state_root != block.state_root
            || response.head.post_manifest_hash != block.post_manifest_hash
            || response.head.projection_root != commitment.projection_root()
            || response.head.logical_tick != commitment.height()
        {
            return Err("formal BFT prefix proof differs from exact pinned head".into());
        }
        verify_projection_inclusion(
            &request.scope_id,
            &signed_request.subject_public_key,
            &response.projection,
            &response.view,
            commitment.projection_root(),
        )?;
        Ok(VerifiedFormalBftReadPageV3 {
            request: request.clone(),
            response,
            proof: verified,
        })
    }
}

/// A proof-checked fixed historical page. This is not an execution proof,
/// latest-head assertion, or current-readiness result.
pub struct VerifiedFormalBftReadPageV3<T> {
    request: FormalBftReadRequestV3,
    response: FormalBftReadResponseV3<T>,
    proof: VerifiedFormalBftPrefixV1,
}

impl<T> VerifiedFormalBftReadPageV3<T> {
    pub fn request(&self) -> &FormalBftReadRequestV3 {
        &self.request
    }
    pub fn response(&self) -> &FormalBftReadResponseV3<T> {
        &self.response
    }
    pub fn certificate(&self) -> &VerifiedBftCommitCertificateV2 {
        self.proof.certificate()
    }
    pub fn proof(&self) -> &VerifiedFormalBftPrefixV1 {
        &self.proof
    }
    pub fn commitment(&self) -> &FormalBftExecutionCommitmentV1 {
        self.proof.commitment()
    }
    pub fn view(&self) -> &T {
        &self.response.view
    }
}

/// Authenticated transport and semantic verifier for the explicit V3 route.
pub struct FormalBftReadClientV3 {
    core: FormalBftClientCore,
    verifier: FormalBftReadVerifierV3,
}

impl FormalBftReadClientV3 {
    pub fn new(
        config: FormalBftReadClientConfigV3,
        anchor: VerifiedFormalReadAnchorV1,
        target: BftProfileTargetV1,
    ) -> Result<Self, WorldServiceClientError> {
        let verifier = FormalBftReadVerifierV3::new(anchor, target, config.exact_target)
            .map_err(WorldServiceClientError::Configuration)?;
        let core = FormalBftClientCore::new(
            FORMAL_BFT_READ_PATH_V3,
            MAX_FORMAL_BFT_READ_RESPONSE_BYTES_V3,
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
    ) -> Result<VerifiedFormalBftReadPageV3<T>, WorldServiceClientError> {
        self.core.read(
            FORMAL_BFT_READ_PATH_V3,
            |scope_id, nonce| self.verifier.request(scope_id, nonce),
            |signed, response| self.verifier.verify_response(signed, response),
        )
    }
}
