//! Producer for the separately versioned, exact-cut formal BFT read route.
//!
//! The caller must obtain `committed_world` and its exact certificate,
//! commitment, and result delta from the durable, replay-verified execution
//! driver. This service independently checks the certified fields and actual
//! World roots; a QC by itself is not treated as execution evidence.
use crate::{
    CanonicalIntentResultV1, authority,
    formal_projection::{ProjectionAudienceV1, ProjectionCommitmentsV1},
    formal_read_error::{FormalReadError, FormalReadResult},
    formal_read_service::authorized_formal_agent_in_world,
    formal_result::{FormalBftResultSuccessorInputV1, FormalBusinessResultTreeV1},
    projection::{self, WorldServiceProjection},
};
use oasis7_bft_protocol::v2::BftCommitCertificateV2;
use oasis7_client_api::{
    formal_projection::ProjectionInclusionV1,
    world_service::{
        FORMAL_BFT_READ_PATH_V2, FormalBftReadHeadV2, FormalBftReadProfileV2,
        FormalBftReadRequestV2, FormalBftReadResponseV2, FormalBftReadTargetV2,
        FormalProjectionAudienceV1, FormalProjectionInclusionV1, FormalReadAnchorRefV1,
        SignedReadRequest, WorldIdentity,
    },
};
use oasis7_formal_bft::{
    BftProfileTargetV1, FormalBftExecutionCommitmentV1, VerifiedBftHandoffTargetV1,
    verify_commit_certificate_token_v2, verify_formal_bft_handoff_v1,
};
use oasis7_formal_protocol::controlled_authority::formal::{
    FormalWorldIdentityV1, VerifiedFormalReadAnchorV1, business_index::BusinessIndexNodeReader,
};
use oasis7_runtime::{World, blake3_hex};

/// Shared verified publication core across formal BFT prefix/header read services.
pub(crate) struct VerifiedBftPrefixPublicationCore {
    pub(crate) handoff_anchor: FormalReadAnchorRefV1,
    pub(crate) target_config_digest: String,
    pub(crate) activation_digest: String,
    pub(crate) world_identity: WorldIdentity,
    pub(crate) chain_id: String,
    pub(crate) projection_root: String,
    pub(crate) committed_world: World,
    pub(crate) projection_tree: ProjectionCommitmentsV1,
}

pub(crate) struct VerifiedBftCutSpec<'a> {
    pub(crate) handoff_anchor: &'a VerifiedFormalReadAnchorV1,
    pub(crate) target_digest: &'a str,
    pub(crate) activation_digest: &'a str,
    pub(crate) committed_world: &'a World,
    pub(crate) result_tree: &'a FormalBusinessResultTreeV1,
    pub(crate) height: u64,
    pub(crate) state_root: &'a str,
    pub(crate) execution_state_root: &'a str,
    pub(crate) post_manifest_hash: &'a str,
    pub(crate) certified_projection_root: &'a str,
    pub(crate) certified_result_root: &'a str,
}

pub(crate) struct BftReadEnvelopeCheck<'a, T> {
    pub(crate) world: &'a WorldIdentity,
    pub(crate) handoff_anchor: &'a FormalReadAnchorRefV1,
    pub(crate) target_config_digest: &'a str,
    pub(crate) activation_digest: &'a str,
    pub(crate) request_target: &'a T,
    pub(crate) expected_target: &'a T,
    pub(crate) scope_id: &'a str,
}

pub(crate) struct CommittedWorldProjectionContext<'a> {
    pub(crate) committed_world: &'a World,
    pub(crate) world_identity: &'a WorldIdentity,
    pub(crate) chain_id: &'a str,
    pub(crate) projection_tree: &'a ProjectionCommitmentsV1,
    pub(crate) projection_root: &'a str,
}

impl VerifiedBftPrefixPublicationCore {
    pub(crate) fn verify(spec: VerifiedBftCutSpec<'_>) -> FormalReadResult<Self> {
        let record = spec.handoff_anchor.head().record();
        validate_committed_world(
            spec.committed_world,
            &record.world,
            spec.height,
            spec.state_root,
            spec.execution_state_root,
            spec.post_manifest_hash,
        )?;
        let projection_tree = crate::formal_projection::commitments_for_world(spec.committed_world)
            .map_err(FormalReadError::Integrity)?;
        let projection_root = projection_tree.root().map_err(FormalReadError::Integrity)?;
        if projection_root != spec.certified_projection_root
            || spec
                .result_tree
                .root()
                .map_err(FormalReadError::Integrity)?
                != spec.certified_result_root
        {
            return Err(FormalReadError::Integrity(
                "formal BFT prefix World/result tree differs from certified roots".into(),
            ));
        }
        let authority_id = spec
            .handoff_anchor
            .authority()
            .authority_id()
            .map_err(|error| FormalReadError::Integrity(error.to_string()))?;
        let handoff_anchor = FormalReadAnchorRefV1 {
            position: record.position,
            record_id: spec.handoff_anchor.head().head().record_id.clone(),
            active_authority_id: authority_id,
        };
        let world_identity = WorldIdentity {
            world_id: record.world.world_id.clone(),
            genesis_digest: record.world.genesis_digest.clone(),
        };
        Ok(Self {
            handoff_anchor,
            target_config_digest: spec.target_digest.to_owned(),
            activation_digest: spec.activation_digest.to_owned(),
            world_identity,
            chain_id: record.world.chain_id.clone(),
            projection_root,
            committed_world: spec.committed_world.clone(),
            projection_tree,
        })
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Internal BFT read response builder couples request validation, envelope binding, projection, and structure checks."
    )]
    pub(crate) fn read_verified_response<Req, Resp, Target, EReq, EResp>(
        &self,
        path: &str,
        signed_request: &SignedReadRequest<Req>,
        validate_request: fn(&Req) -> Result<(), EReq>,
        envelope: BftReadEnvelopeCheck<'_, Target>,
        current_auth: Option<&World>,
        build_response: impl FnOnce(
            &Self,
            &Req,
            FormalProjectionInclusionV1,
            WorldServiceProjection,
        ) -> Resp,
        validate_response: fn(&Resp, &Req) -> Result<(), EResp>,
    ) -> FormalReadResult<Resp>
    where
        Req: serde::Serialize,
        Target: PartialEq,
        EReq: std::fmt::Display,
        EResp: std::fmt::Display,
    {
        let (projection, view) = verify_signed_bft_envelope_and_project(
            path,
            signed_request,
            validate_request,
            &self.world_identity,
            &self.handoff_anchor,
            &self.target_config_digest,
            &self.activation_digest,
            envelope,
            CommittedWorldProjectionContext {
                committed_world: &self.committed_world,
                world_identity: &self.world_identity,
                chain_id: &self.chain_id,
                projection_tree: &self.projection_tree,
                projection_root: &self.projection_root,
            },
            current_auth,
        )?;
        let response = build_response(self, &signed_request.request, projection, view);
        validate_response(&response, &signed_request.request)
            .map_err(|error| FormalReadError::Integrity(error.to_string()))?;
        Ok(response)
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "Internal BFT read envelope verification binds the exact publication digests and projection context across V2/V3/V4 routes."
)]
fn verify_signed_bft_envelope_and_project<Req, Target, E>(
    path: &str,
    signed_request: &SignedReadRequest<Req>,
    validate_request: fn(&Req) -> Result<(), E>,
    expected_world: &WorldIdentity,
    expected_handoff_anchor: &FormalReadAnchorRefV1,
    expected_target_config_digest: &str,
    expected_activation_digest: &str,
    envelope: BftReadEnvelopeCheck<'_, Target>,
    projection_ctx: CommittedWorldProjectionContext<'_>,
    current_auth: Option<&World>,
) -> FormalReadResult<(FormalProjectionInclusionV1, WorldServiceProjection)>
where
    Req: serde::Serialize,
    Target: PartialEq,
    E: std::fmt::Display,
{
    authority::verify_read_request(path, signed_request)
        .map_err(FormalReadError::RequestRejected)?;
    validate_request(&signed_request.request)
        .map_err(|error| FormalReadError::RequestRejected(error.to_string()))?;
    if envelope.world != expected_world
        || envelope.handoff_anchor != expected_handoff_anchor
        || envelope.target_config_digest != expected_target_config_digest
        || envelope.activation_digest != expected_activation_digest
        || envelope.request_target != envelope.expected_target
    {
        return Err(FormalReadError::RequestRejected(
            "formal BFT request differs from exact publication".into(),
        ));
    }
    authorize_and_project_committed_world(
        projection_ctx,
        envelope.scope_id,
        &signed_request.subject_public_key,
        current_auth,
    )
}

pub(crate) fn authorize_and_project_committed_world(
    ctx: CommittedWorldProjectionContext<'_>,
    scope_id: &str,
    subject_public_key: &str,
    current_auth: Option<&World>,
) -> FormalReadResult<(FormalProjectionInclusionV1, WorldServiceProjection)> {
    let authorized_agent = if scope_id == "public" {
        None
    } else {
        let current_auth = current_auth.ok_or_else(|| {
            FormalReadError::NotReady(
                "current authorization World is unavailable for private BFT read".into(),
            )
        })?;
        validate_world_identity(current_auth, ctx.world_identity, Some(ctx.chain_id))
            .map_err(FormalReadError::GrantRejected)?;
        authorized_formal_agent_in_world(current_auth, scope_id, subject_public_key)?
    };
    let view = projection::from_formal_committed_world(
        ctx.committed_world,
        authorized_agent,
        subject_public_key,
    )
    .map_err(FormalReadError::Integrity)?;
    let audience = if let Some(agent) = authorized_agent {
        ProjectionAudienceV1::agent(agent, subject_public_key.to_owned())
            .map_err(FormalReadError::Integrity)?
    } else {
        ProjectionAudienceV1::public()
    };
    let inclusion = ctx
        .projection_tree
        .inclusion(&audience)
        .map_err(FormalReadError::Integrity)?;
    inclusion
        .verify(&audience, &view, ctx.projection_root)
        .map_err(FormalReadError::Integrity)?;
    Ok((to_wire_inclusion(inclusion), view))
}

/// Inputs supplied by the route adapter from operator pins and the durable
/// execution driver's exact committed-cut reread. No network field is used
/// to select the target or the World.
pub struct FormalBftReadPublicationInputV2<'a> {
    pub handoff_anchor: VerifiedFormalReadAnchorV1,
    pub target_config: BftProfileTargetV1,
    pub exact_target: FormalBftReadTargetV2,
    pub certificate: &'a BftCommitCertificateV2,
    pub commitment: &'a FormalBftExecutionCommitmentV1,
    pub committed_world: &'a World,
    pub new_results: &'a [CanonicalIntentResultV1],
    pub h_result_tree: &'a FormalBusinessResultTreeV1,
    pub h_result_index_reader: &'a dyn BusinessIndexNodeReader,
}

/// Immutable publication for the one locally pinned H+1 block.
///
/// Construction is deliberately explicit about the H-qualified anchor and
/// operator-selected exact block ID. It does not follow a later head. Private
/// readers must additionally be authorized against a separately supplied
/// current World on every `read` call.
pub struct FormalBftReadPublicationV2 {
    handoff_anchor: FormalReadAnchorRefV1,
    target_config_digest: String,
    activation_digest: String,
    exact_target: FormalBftReadTargetV2,
    world_identity: WorldIdentity,
    chain_id: String,
    head: FormalBftReadHeadV2,
    certificate_cbor_hex: String,
    commitment_cbor_hex: String,
    committed_world: World,
    projection_tree: ProjectionCommitmentsV1,
}

impl FormalBftReadPublicationV2 {
    pub fn new(input: FormalBftReadPublicationInputV2<'_>) -> FormalReadResult<Self> {
        require_private_input_safe_light_proof(&input.certificate.proposal.block)?;
        let record = input.handoff_anchor.head().record();
        let handoff = verify_formal_bft_handoff_v1(&input.handoff_anchor, input.target_config)
            .map_err(FormalReadError::Integrity)?;
        validate_exact_target(&handoff, &input.exact_target)?;
        let h_result_root = input
            .h_result_tree
            .root()
            .map_err(FormalReadError::Integrity)?;
        if h_result_root != record.result_root {
            return Err(FormalReadError::Integrity(
                "BFT publication H result tree differs from qualified anchor".into(),
            ));
        }

        let block = &input.certificate.proposal.block;
        let schedule = handoff
            .initial_schedule_for_commitment(input.commitment, block)
            .map_err(FormalReadError::Integrity)?;
        let verified = verify_commit_certificate_token_v2(&schedule, input.certificate)
            .map_err(FormalReadError::Integrity)?;
        if verified.block_id() != input.exact_target.block_id {
            return Err(FormalReadError::Integrity(
                "BFT certificate differs from operator-pinned exact block".into(),
            ));
        }
        input
            .certificate
            .validate_wire_bounds()
            .map_err(FormalReadError::Integrity)?;

        validate_committed_world(
            input.committed_world,
            &record.world,
            block.height,
            block.state_root.as_str(),
            block.execution_state_root.as_str(),
            block.post_manifest_hash.as_str(),
        )?;

        let projection_tree =
            crate::formal_projection::commitments_for_world(input.committed_world)
                .map_err(FormalReadError::Integrity)?;
        let projection_root = projection_tree.root().map_err(FormalReadError::Integrity)?;
        if projection_root != input.commitment.projection_root() {
            return Err(FormalReadError::Integrity(
                "BFT committed World differs from certified projection root".into(),
            ));
        }

        let result_update =
            FormalBusinessResultTreeV1::extend_bft_successor(FormalBftResultSuccessorInputV1 {
                world: input.committed_world,
                identity: &record.world,
                height: block.height,
                parent_result_root: &record.result_root,
                execution_state_root: input.commitment.execution_state_root(),
                previous: input.h_result_tree,
                new_results: input.new_results,
                reader: input.h_result_index_reader,
            })
            .map_err(FormalReadError::Integrity)?;
        if result_update
            .tree
            .root()
            .map_err(FormalReadError::Integrity)?
            != input.commitment.result_root()
        {
            return Err(FormalReadError::Integrity(
                "BFT committed World differs from certified result root".into(),
            ));
        }

        let certificate_bytes = oasis7_wasm_abi::encode_canonical_cbor(input.certificate)
            .map_err(|error| FormalReadError::Integrity(error.to_string()))?;
        let commitment_bytes = input
            .commitment
            .canonical_bytes()
            .map_err(FormalReadError::Integrity)?;
        let authority_id = input
            .handoff_anchor
            .authority()
            .authority_id()
            .map_err(|error| FormalReadError::Integrity(error.to_string()))?;
        let handoff_anchor = FormalReadAnchorRefV1 {
            position: record.position,
            record_id: input.handoff_anchor.head().head().record_id.clone(),
            active_authority_id: authority_id,
        };
        let world_identity = WorldIdentity {
            world_id: record.world.world_id.clone(),
            genesis_digest: record.world.genesis_digest.clone(),
        };
        let head = FormalBftReadHeadV2 {
            height: block.height,
            block_id: verified.block_id().to_owned(),
            execution_block_hash: block.execution_block_hash.clone(),
            state_root: block.state_root.clone(),
            post_manifest_hash: block.post_manifest_hash.clone(),
            projection_root,
            logical_tick: input.commitment.height(),
        };
        Ok(Self {
            handoff_anchor,
            target_config_digest: handoff.target_digest().to_owned(),
            activation_digest: handoff.activation_digest().to_owned(),
            exact_target: input.exact_target,
            world_identity,
            chain_id: record.world.chain_id.clone(),
            head,
            certificate_cbor_hex: hex::encode(certificate_bytes),
            commitment_cbor_hex: hex::encode(commitment_bytes),
            committed_world: input.committed_world.clone(),
            projection_tree,
        })
    }

    pub fn exact_target(&self) -> &FormalBftReadTargetV2 {
        &self.exact_target
    }

    /// Verify the caller and produce the exact fixed-cut view. `current_auth`
    /// is required for private scopes and must be read from the current
    /// authorization provider, never substituted with the historical World.
    pub fn read(
        &self,
        signed_request: &SignedReadRequest<FormalBftReadRequestV2>,
        current_auth: Option<&World>,
    ) -> FormalReadResult<FormalBftReadResponseV2<WorldServiceProjection>> {
        let request = &signed_request.request;
        let (projection, view) = verify_signed_bft_envelope_and_project(
            FORMAL_BFT_READ_PATH_V2,
            signed_request,
            FormalBftReadRequestV2::validate,
            &self.world_identity,
            &self.handoff_anchor,
            &self.target_config_digest,
            &self.activation_digest,
            BftReadEnvelopeCheck {
                world: &request.world,
                handoff_anchor: &request.handoff_anchor,
                target_config_digest: &request.target_config_digest,
                activation_digest: &request.activation_digest,
                request_target: &request.exact_target,
                expected_target: &self.exact_target,
                scope_id: &request.scope_id,
            },
            CommittedWorldProjectionContext {
                committed_world: &self.committed_world,
                world_identity: &self.world_identity,
                chain_id: &self.chain_id,
                projection_tree: &self.projection_tree,
                projection_root: &self.head.projection_root,
            },
            current_auth,
        )?;
        let response = FormalBftReadResponseV2 {
            schema_version: 2,
            contract_version: 2,
            profile: FormalBftReadProfileV2::bft_v1(),
            world: self.world_identity.clone(),
            scope_id: request.scope_id.clone(),
            observation_nonce: request.observation_nonce.clone(),
            handoff_anchor: self.handoff_anchor.clone(),
            target_config_digest: self.target_config_digest.clone(),
            activation_digest: self.activation_digest.clone(),
            exact_target: self.exact_target.clone(),
            head: self.head.clone(),
            certificate_cbor_hex: self.certificate_cbor_hex.clone(),
            execution_commitment_cbor_hex: self.commitment_cbor_hex.clone(),
            projection,
            view,
        };
        response
            .validate_structure(request)
            .map_err(|error| FormalReadError::Integrity(error.to_string()))?;
        Ok(response)
    }
}

fn validate_exact_target(
    handoff: &VerifiedBftHandoffTargetV1,
    exact_target: &FormalBftReadTargetV2,
) -> FormalReadResult<()> {
    exact_target
        .validate()
        .map_err(|error| FormalReadError::Integrity(error.to_string()))?;
    if exact_target.height
        != handoff
            .activation_height()
            .map_err(FormalReadError::Integrity)?
    {
        return Err(FormalReadError::NotReady(
            "formal BFT publication is not the exact H+1 cut".into(),
        ));
    }
    Ok(())
}

/// Existing V2 block IDs authenticate the raw action bytes. Publicly sending
/// that QC would disclose every subject's input; a projection grant cannot
/// authorize those unrelated inputs. Only the exact empty-vector encoding is
/// safe until a separate header-only proof version exists.
pub(crate) fn require_private_input_safe_light_proof(
    block: &oasis7_bft_protocol::v2::BftBlockV2,
) -> FormalReadResult<()> {
    if block.actions_cbor != [0x80] {
        return Err(FormalReadError::NotReady(
            "action-bearing BFT blocks require a private-input-safe light proof version".into(),
        ));
    }
    Ok(())
}

pub(crate) fn require_exact_prefix_cut(
    actual_height: u64,
    expected_height: u64,
    actual_id: &str,
    expected_id: &str,
) -> FormalReadResult<()> {
    if actual_height != expected_height || actual_id != expected_id {
        return Err(FormalReadError::Integrity(
            "formal BFT prefix differs from independently pinned exact cut".into(),
        ));
    }
    Ok(())
}

pub(crate) fn validate_committed_world(
    world: &World,
    identity: &FormalWorldIdentityV1,
    height: u64,
    semantic_state_root: &str,
    execution_state_root: &str,
    post_manifest_hash: &str,
) -> FormalReadResult<()> {
    validate_world_identity(
        world,
        &WorldIdentity {
            world_id: identity.world_id.clone(),
            genesis_digest: identity.genesis_digest.clone(),
        },
        Some(identity.chain_id.as_str()),
    )
    .map_err(FormalReadError::Integrity)?;
    if world.state().time != height {
        return Err(FormalReadError::Integrity(
            "BFT publication World tick differs from certified height".into(),
        ));
    }
    let snapshot_bytes = oasis7_world_state::codec::snapshot_cbor(&world.snapshot())
        .map_err(|error| FormalReadError::Integrity(error.to_string()))?;
    if blake3_hex(&snapshot_bytes) != execution_state_root {
        return Err(FormalReadError::Integrity(
            "BFT publication snapshot differs from certified execution root".into(),
        ));
    }
    let state_root = world
        .execution_state_identity()
        .map_err(|error| FormalReadError::Integrity(format!("{error:?}")))?
        .state_root_hash;
    if state_root != semantic_state_root {
        return Err(FormalReadError::Integrity(
            "BFT publication semantic state differs from certified root".into(),
        ));
    }
    let manifest = world
        .current_manifest_hash()
        .map_err(|error| FormalReadError::Integrity(format!("{error:?}")))?;
    if manifest != post_manifest_hash {
        return Err(FormalReadError::Integrity(
            "BFT publication manifest differs from certified post manifest".into(),
        ));
    }
    Ok(())
}

pub(crate) fn validate_world_identity(
    world: &World,
    identity: &WorldIdentity,
    chain_id: Option<&str>,
) -> Result<(), String> {
    let manifest = world.chain_resource_manifest();
    if manifest.world_id != identity.world_id
        || manifest.genesis_ref.as_deref() != Some(identity.genesis_digest.as_str())
        || chain_id.is_some_and(|expected| manifest.chain_id != expected)
    {
        return Err("BFT read World identity differs from the fixed publication".into());
    }
    Ok(())
}

pub(crate) fn to_wire_inclusion(inclusion: ProjectionInclusionV1) -> FormalProjectionInclusionV1 {
    FormalProjectionInclusionV1 {
        schema_version: inclusion.schema_version,
        audience: FormalProjectionAudienceV1 {
            scope_id: inclusion.audience.scope_id,
            reader_public_key: inclusion.audience.reader_public_key,
        },
        leaf_index: inclusion.leaf_index,
        leaf_count: inclusion.leaf_count,
        siblings: inclusion.siblings,
    }
}

// tier_full(slow): Formal BFT read-service proof verification & multi-epoch replay suite (>= 300 LOC)
#[cfg(all(test, feature = "test_tier_full"))]
#[path = "formal_bft_read_service_tests.rs"]
mod tests;
