//! Signed test anchors for exact snapshot bytes shared by Runtime and Host.
use crate::fixtures;
use oasis7_formal_protocol::controlled_authority::formal::{
    CanonicalRecordV1, FormalCompletionBranchV1, FormalRecordKindV1, FormalWorldIdentityV1,
    InitialActivationTrustV1, VerifiedFormalReadAnchorV1, initial_activation_input_bytes,
    initial_activation_signing_bytes, verify_formal_qualified, verify_initial_activation,
};
use oasis7_formal_protocol::controlled_authority::replicated_protocol::ArtifactRole;

pub fn build_anchor_for_snapshot(
    snapshot_cbor: &[u8],
    world: FormalWorldIdentityV1,
    position: u64,
) -> VerifiedFormalReadAnchorV1 {
    let target_position = position.max(1);
    let snapshot_root = blake3::hash(snapshot_cbor).to_hex().to_string();
    let (mut certificate, _, _, _) = fixtures::initial_with_profile(2);
    certificate.body.authority.world = world;
    for binding in [
        &mut certificate.body.authority.primary,
        &mut certificate.body.authority.replica,
    ] {
        binding.instance.world_id = certificate.body.authority.world.world_id.clone();
        binding.instance.chain_id = certificate.body.authority.world.chain_id.clone();
        binding.instance.genesis_digest = certificate.body.authority.world.genesis_digest.clone();
    }
    certificate.body.initial_state_root = snapshot_root.clone();
    certificate
        .body
        .artifact_roots
        .insert(ArtifactRole::Snapshot, snapshot_root.clone());
    certificate.signature_hex = fixtures::sign(
        initial_activation_signing_bytes(&certificate.body).unwrap(),
        9,
    );

    let trust = InitialActivationTrustV1 {
        issuer_public_key: fixtures::public(9),
        world: certificate.body.authority.world.clone(),
        initial_state_root: certificate.body.initial_state_root.clone(),
        governing_manifest_digest: certificate.body.governing_manifest_digest.clone(),
        recovery_policy_digest: certificate.body.recovery_policy.digest().unwrap(),
    };
    let authority = verify_initial_activation(&certificate, &trust).unwrap();
    let input = blake3::hash(&initial_activation_input_bytes(&certificate).unwrap())
        .to_hex()
        .to_string();
    let mut initial_roots = certificate.body.artifact_roots.clone();
    initial_roots.insert(ArtifactRole::Input, input.clone());
    let initial_record = CanonicalRecordV1 {
        schema_version: 1,
        durable_set_transition_digest: None,
        kind: FormalRecordKindV1::InitialActivation,
        world: authority.definition().world.clone(),
        position: 1,
        parent_record_id: authority
            .definition()
            .world
            .genesis_head()
            .unwrap()
            .record_id,
        original_authority_id: authority.authority_id().unwrap(),
        original_epoch: 1,
        activation_ref: authority.activation_ref().to_owned(),
        request_digest: fixtures::h(51),
        payload_digest: input,
        frozen_reservation_id: None,
        runtime_manifest_digest: certificate.body.runtime_manifest_digest.clone(),
        governing_manifest_digest: certificate.body.governing_manifest_digest.clone(),
        execution_policy_digest: certificate.body.execution_policy_digest.clone(),
        before_state_root: snapshot_root.clone(),
        after_state_root: snapshot_root.clone(),
        action_root: fixtures::h(52),
        event_root: fixtures::h(53),
        result_root: fixtures::h(54),
        projection_root: fixtures::h(55),
        artifact_roots: initial_roots,
        handoff: None,
    };
    let initial_proof = fixtures::proof(
        initial_record,
        &authority,
        FormalCompletionBranchV1::Normal,
        None,
        None,
        4,
        5,
        6,
    );
    let mut anchor =
        VerifiedFormalReadAnchorV1::from_initial(&certificate, &trust, &initial_proof).unwrap();

    for _step_pos in 2..=target_position {
        anchor = advance_root(&anchor, snapshot_root.clone(), None);
    }
    anchor
}

/// Sign a single successor of this exact verified head. Other fixture roots
/// remain synthetic. Supply the committed action root when exercising Host.
pub fn advance_snapshot(
    anchor: &VerifiedFormalReadAnchorV1,
    snapshot_cbor: &[u8],
    action_root: Option<&str>,
) -> VerifiedFormalReadAnchorV1 {
    advance_root(
        anchor,
        blake3::hash(snapshot_cbor).to_hex().to_string(),
        action_root,
    )
}
fn advance_root(
    anchor: &VerifiedFormalReadAnchorV1,
    snapshot_root: String,
    action_root: Option<&str>,
) -> VerifiedFormalReadAnchorV1 {
    let authority = anchor.authority();
    let frozen = fixtures::frozen(authority, anchor.head(), None);
    let mut step_record = fixtures::execution(authority, &frozen);
    if let Some(root) = action_root {
        step_record.action_root = root.to_owned();
    }
    step_record.after_state_root = snapshot_root.clone();
    step_record
        .artifact_roots
        .insert(ArtifactRole::Snapshot, snapshot_root);
    let step_proof = fixtures::proof(
        step_record,
        authority,
        FormalCompletionBranchV1::Normal,
        None,
        Some(frozen),
        4,
        5,
        6,
    );
    let commit =
        verify_formal_qualified(&step_proof, authority, Some(anchor.head()), None).unwrap();
    anchor
        .after_verified_commit(authority.clone(), commit)
        .unwrap()
}
