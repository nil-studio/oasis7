//! Publication of an exact, durable, replay-verified H-to-tip prefix cut.
//! The route adapter supplies the actual driver cut; protocol QC verification
//! alone never establishes execution, storage or current authorization.
use crate::{
    formal_bft_read_service::{
        BftReadEnvelopeCheck, VerifiedBftCutSpec, VerifiedBftPrefixPublicationCore,
        require_exact_prefix_cut, require_private_input_safe_light_proof,
    },
    formal_read_error::{FormalReadError, FormalReadResult},
    formal_result::FormalBusinessResultTreeV1,
    projection::WorldServiceProjection,
};
use oasis7_client_api::world_service::{
    FORMAL_BFT_READ_PATH_V3, FormalBftReadHeadV3, FormalBftReadProfileV3, FormalBftReadRequestV3,
    FormalBftReadResponseV3, FormalBftReadTargetV3, SignedReadRequest,
};
use oasis7_formal_bft::{
    BftProfileTargetV1, FormalBftCertifiedPrefixV1, verify_formal_bft_handoff_v1,
};
use oasis7_formal_protocol::controlled_authority::formal::VerifiedFormalReadAnchorV1;
use oasis7_runtime::World;

/// All state and evidence come from the same strict durable cut reread.
/// The current private authorization provider is separate and required at read.
pub struct FormalBftReadPublicationInputV3<'a> {
    pub handoff_anchor: VerifiedFormalReadAnchorV1,
    pub target_config: BftProfileTargetV1,
    pub exact_target: FormalBftReadTargetV3,
    pub certified_prefix: &'a FormalBftCertifiedPrefixV1,
    pub committed_world: &'a World,
    pub result_tree: &'a FormalBusinessResultTreeV1,
}

pub struct FormalBftReadPublicationV3 {
    core: VerifiedBftPrefixPublicationCore,
    exact_target: FormalBftReadTargetV3,
    head: FormalBftReadHeadV3,
    prefix_cbor_hex: String,
}
impl FormalBftReadPublicationV3 {
    pub fn new(input: FormalBftReadPublicationInputV3<'_>) -> FormalReadResult<Self> {
        for entry in &input.certified_prefix.entries {
            require_private_input_safe_light_proof(&entry.certificate.proposal.block)?;
        }
        input
            .exact_target
            .validate()
            .map_err(|error| FormalReadError::Integrity(error.to_string()))?;
        let handoff = verify_formal_bft_handoff_v1(&input.handoff_anchor, input.target_config)
            .map_err(FormalReadError::Integrity)?;
        let proof = input
            .certified_prefix
            .verify(&handoff)
            .map_err(FormalReadError::Integrity)?;
        let block = proof.certificate().block();
        let commitment = proof.commitment();
        require_exact_prefix_cut(
            block.height,
            input.exact_target.height,
            proof.certificate().block_id(),
            &input.exact_target.block_id,
        )?;
        let core = VerifiedBftPrefixPublicationCore::verify(VerifiedBftCutSpec {
            handoff_anchor: &input.handoff_anchor,
            target_digest: handoff.target_digest(),
            activation_digest: handoff.activation_digest(),
            committed_world: input.committed_world,
            result_tree: input.result_tree,
            height: block.height,
            state_root: &block.state_root,
            execution_state_root: &block.execution_state_root,
            post_manifest_hash: &block.post_manifest_hash,
            certified_projection_root: commitment.projection_root(),
            certified_result_root: commitment.result_root(),
        })?;
        let head = FormalBftReadHeadV3 {
            height: block.height,
            block_id: proof.certificate().block_id().to_owned(),
            execution_block_hash: block.execution_block_hash.clone(),
            state_root: block.state_root.clone(),
            post_manifest_hash: block.post_manifest_hash.clone(),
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
    pub fn exact_target(&self) -> &FormalBftReadTargetV3 {
        &self.exact_target
    }

    /// Verify the caller and produce the exact fixed-cut view. `current_auth`
    /// is required for private scopes and must be read from the current
    /// authorization provider, never substituted with the historical World.
    pub fn read(
        &self,
        signed_request: &SignedReadRequest<FormalBftReadRequestV3>,
        current_auth: Option<&World>,
    ) -> FormalReadResult<FormalBftReadResponseV3<WorldServiceProjection>> {
        let request = &signed_request.request;
        let (projection, view) = self.core.verify_signed_read_and_project(
            FORMAL_BFT_READ_PATH_V3,
            signed_request,
            FormalBftReadRequestV3::validate,
            BftReadEnvelopeCheck {
                world: &request.world,
                handoff_anchor: &request.handoff_anchor,
                target_config_digest: &request.target_config_digest,
                activation_digest: &request.activation_digest,
                request_target: &request.exact_target,
                expected_target: &self.exact_target,
                scope_id: &request.scope_id,
            },
            current_auth,
        )?;
        let response = FormalBftReadResponseV3 {
            schema_version: 3,
            contract_version: 3,
            profile: FormalBftReadProfileV3::bft_v1(),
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
