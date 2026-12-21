//! Header-only public proofs for an exact, durable wire-3 execution cut.
//! The route adapter supplies the actual driver cut; protocol QC verification
//! alone never establishes execution, storage or current authorization.
use crate::{
    authority,
    formal_bft_read_service::{VerifiedBftCutSpec, VerifiedBftPrefixPublicationCore},
    formal_read_error::{FormalReadError, FormalReadResult},
    formal_result::FormalBusinessResultTreeV1,
    projection::WorldServiceProjection,
};
use oasis7_client_api::world_service::{
    FORMAL_BFT_HEADER_READ_PATH_V4, FormalBftHeaderReadHeadV4, FormalBftHeaderReadProfileV4,
    FormalBftHeaderReadRequestV4, FormalBftHeaderReadResponseV4, FormalBftHeaderReadTargetV4,
    SignedReadRequest,
};
use oasis7_formal_bft::{
    BftProfileTargetV2, FormalBftCertifiedHeaderPrefixV3, verify_formal_bft_handoff_v2,
};
use oasis7_formal_protocol::controlled_authority::formal::VerifiedFormalReadAnchorV1;
use oasis7_runtime::World;

/// All state and evidence come from the same strict durable cut reread.
/// The current private authorization provider is separate and required at read.
pub struct FormalBftHeaderReadPublicationInputV4<'a> {
    pub handoff_anchor: VerifiedFormalReadAnchorV1,
    pub target_config: BftProfileTargetV2,
    pub exact_target: FormalBftHeaderReadTargetV4,
    pub certified_prefix: &'a FormalBftCertifiedHeaderPrefixV3,
    pub committed_world: &'a World,
    pub result_tree: &'a FormalBusinessResultTreeV1,
}

pub struct FormalBftHeaderReadPublicationV4 {
    core: VerifiedBftPrefixPublicationCore,
    exact_target: FormalBftHeaderReadTargetV4,
    head: FormalBftHeaderReadHeadV4,
    prefix_cbor_hex: String,
}
impl FormalBftHeaderReadPublicationV4 {
    pub fn new(input: FormalBftHeaderReadPublicationInputV4<'_>) -> FormalReadResult<Self> {
        input
            .exact_target
            .validate()
            .map_err(|error| FormalReadError::Integrity(error.to_string()))?;
        let handoff = verify_formal_bft_handoff_v2(&input.handoff_anchor, input.target_config)
            .map_err(FormalReadError::Integrity)?;
        let proof = input
            .certified_prefix
            .verify(&handoff)
            .map_err(FormalReadError::Integrity)?;
        let block = &proof.certificate().certified_header().header;
        let commitment = proof.commitment();
        if commitment.height != input.exact_target.height
            || proof.certificate().block_id() != input.exact_target.header_id
        {
            return Err(FormalReadError::Integrity(
                "formal BFT prefix differs from independently pinned exact cut".into(),
            ));
        }
        let core = VerifiedBftPrefixPublicationCore::verify(VerifiedBftCutSpec {
            handoff_anchor: &input.handoff_anchor,
            target_digest: handoff.target_digest(),
            activation_digest: handoff.activation_digest(),
            committed_world: input.committed_world,
            result_tree: input.result_tree,
            height: commitment.height,
            state_root: &commitment.state_root,
            execution_state_root: &commitment.execution_state_root,
            post_manifest_hash: &commitment.post_manifest_hash,
            certified_projection_root: commitment.projection_root(),
            certified_result_root: commitment.result_root(),
        })?;
        let head = FormalBftHeaderReadHeadV4 {
            height: commitment.height,
            header_id: proof.certificate().block_id().to_owned(),
            execution_commitment_hash: block.execution_commitment_hash.clone(),
            state_root: commitment.state_root.clone(),
            post_manifest_hash: commitment.post_manifest_hash.clone(),
            projection_root: core.projection_root.clone(),
            logical_tick: commitment.height(),
        };
        let prefix_cbor_hex = hex::encode(
            input
                .certified_prefix
                .canonical_bytes()
                .map_err(FormalReadError::Integrity)?,
        );
        Ok(Self {
            core,
            exact_target: input.exact_target,
            head,
            prefix_cbor_hex,
        })
    }
    pub fn exact_target(&self) -> &FormalBftHeaderReadTargetV4 {
        &self.exact_target
    }

    /// Verify the caller and produce the exact fixed-cut view. `current_auth`
    /// is required for private scopes and must be read from the current
    /// authorization provider, never substituted with the historical World.
    pub fn read(
        &self,
        signed_request: &SignedReadRequest<FormalBftHeaderReadRequestV4>,
        current_auth: Option<&World>,
    ) -> FormalReadResult<FormalBftHeaderReadResponseV4<WorldServiceProjection>> {
        authority::verify_read_request(FORMAL_BFT_HEADER_READ_PATH_V4, signed_request)
            .map_err(FormalReadError::RequestRejected)?;
        let request = &signed_request.request;
        request
            .validate()
            .map_err(|error| FormalReadError::RequestRejected(error.to_string()))?;
        if !self.core.matches_request_envelope(
            &request.world,
            &request.handoff_anchor,
            &request.target_config_digest,
            &request.activation_digest,
        ) || request.exact_target != self.exact_target
        {
            return Err(FormalReadError::RequestRejected(
                "formal BFT request differs from exact publication".into(),
            ));
        }

        let (projection, view) = self.core.authorize_and_project(
            &request.scope_id,
            &signed_request.subject_public_key,
            current_auth,
        )?;
        let response = FormalBftHeaderReadResponseV4 {
            schema_version: 4,
            contract_version: 4,
            profile: FormalBftHeaderReadProfileV4::bft_v1(),
            world: self.core.world_identity.clone(),
            scope_id: request.scope_id.clone(),
            observation_nonce: request.observation_nonce.clone(),
            handoff_anchor: self.core.handoff_anchor.clone(),
            target_config_digest: self.core.target_config_digest.clone(),
            activation_digest: self.core.activation_digest.clone(),
            exact_target: self.exact_target.clone(),
            head: self.head.clone(),
            certified_prefix_cbor_hex: self.prefix_cbor_hex.clone(),
            projection,
            view,
        };
        response
            .validate_structure(request)
            .map_err(|error| FormalReadError::Integrity(error.to_string()))?;
        Ok(response)
    }
}
