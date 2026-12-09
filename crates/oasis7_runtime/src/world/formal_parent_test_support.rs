//! Test-only helper that constructs real, cryptographically-signed profile-2
//! `VerifiedFormalReadAnchorV1` anchors via `oasis7_formal_fixture_support` and
//! verifies `VerifiedFormalRetainedHistoryParentV1` through production `verify()`.
//! This retires the `oasis7_world_state/test-support` feature while keeping
//! `VerifiedFormalRetainedHistoryParentV1`'s private fields non-forgeable.
use crate::formal_retained_history::VerifiedFormalRetainedHistoryParentV1;
use oasis7_formal_fixture_support::fixtures;
use oasis7_formal_protocol::controlled_authority::replicated_protocol::ArtifactRole;
use oasis7_formal_protocol::controlled_authority::formal::{
    CanonicalRecordV1, FormalCompletionBranchV1, FormalRecordKindV1, FormalWorldIdentityV1,
    InitialActivationTrustV1, VerifiedFormalReadAnchorV1, initial_activation_input_bytes,
    initial_activation_signing_bytes, verify_formal_qualified, verify_initial_activation,
};

fn build_anchor_for_snapshot(
    snapshot_cbor: &[u8],
    world: FormalWorldIdentityV1,
    position: u64,
) -> VerifiedFormalReadAnchorV1 {
    let target_position = position.max(1);
    let snapshot_root = blake3::hash(snapshot_cbor).to_hex().to_string();
    let (mut certificate, _, _, _) = fixtures::initial_with_profile(2);
    certificate.body.authority.world = world;
    certificate.body.initial_state_root = snapshot_root.clone();
    certificate
        .body
        .artifact_roots
        .insert(ArtifactRole::Snapshot, snapshot_root.clone());
    certificate.signature_hex =
        fixtures::sign(initial_activation_signing_bytes(&certificate.body).unwrap(), 9);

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
    let base_roots = certificate.body.artifact_roots.clone();
    let mut initial_roots = base_roots.clone();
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
    let mut anchor = VerifiedFormalReadAnchorV1::from_initial(&certificate, &trust, &initial_proof)
        .unwrap();

    for step_pos in 2..=target_position {
        let step_input_digest = fixtures::h((step_pos % 200) as u8 + 10);
        let mut step_roots = base_roots.clone();
        step_roots.insert(ArtifactRole::Input, step_input_digest.clone());
        let step_record = CanonicalRecordV1 {
            schema_version: 1,
            durable_set_transition_digest: None,
            kind: FormalRecordKindV1::Execution,
            world: authority.definition().world.clone(),
            position: step_pos,
            parent_record_id: anchor.head().head().record_id,
            original_authority_id: authority.authority_id().unwrap(),
            original_epoch: 1,
            activation_ref: authority.activation_ref().to_owned(),
            request_digest: fixtures::h(61),
            payload_digest: step_input_digest,
            frozen_reservation_id: None,
            runtime_manifest_digest: certificate.body.runtime_manifest_digest.clone(),
            governing_manifest_digest: certificate.body.governing_manifest_digest.clone(),
            execution_policy_digest: certificate.body.execution_policy_digest.clone(),
            before_state_root: anchor.head().record().after_state_root.clone(),
            after_state_root: snapshot_root.clone(),
            action_root: fixtures::h(63),
            event_root: fixtures::h(64),
            result_root: fixtures::h(65),
            projection_root: fixtures::h(66),
            artifact_roots: step_roots,
            handoff: None,
        };
        let step_proof = fixtures::proof(
            step_record,
            &authority,
            FormalCompletionBranchV1::Normal,
            None,
            None,
            4,
            5,
            6,
        );
        let commit = verify_formal_qualified(&step_proof, &authority, Some(anchor.head()), None)
            .unwrap();
        anchor = anchor
            .after_verified_commit(authority.clone(), commit)
            .unwrap();
    }
    anchor
}

pub(crate) fn verified_parent_for_snapshot(
    snapshot_cbor: &[u8],
) -> VerifiedFormalRetainedHistoryParentV1 {
    let world = FormalWorldIdentityV1 {
        world_id: "world".into(),
        chain_id: "chain".into(),
        genesis_digest: fixtures::h(8),
    };
    let anchor = build_anchor_for_snapshot(snapshot_cbor, world, 1);
    VerifiedFormalRetainedHistoryParentV1::verify(&anchor, snapshot_cbor).unwrap()
}

pub(crate) fn verified_parent_for_governance_snapshot(
    snapshot_cbor: &[u8],
    world: FormalWorldIdentityV1,
    position: u64,
) -> VerifiedFormalRetainedHistoryParentV1 {
    let anchor = build_anchor_for_snapshot(snapshot_cbor, world, position);
    VerifiedFormalRetainedHistoryParentV1::verify(&anchor, snapshot_cbor).unwrap()
}
