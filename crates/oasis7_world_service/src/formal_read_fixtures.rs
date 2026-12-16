//! Shared test-only cryptographic fixtures over an actual restored World.
//! Fixture signatures assume trusted test authorities; they do not qualify a
//! production provider, deploy endpoints or prove physical fault independence.
#![allow(
    dead_code,
    reason = "Shared test fixtures are included by several binaries with different helper needs"
)]
use crate::{authority, projection::WorldServiceProjection};
use oasis7_formal_protocol::controlled_authority::formal::*;
use oasis7_runtime::World;
pub(crate) use oasis7_runtime::formal_read_fixtures::{h, public, qualified_proof, sign};

fn world_service_projection_root(world: &World) -> String {
    crate::formal_projection::commitments_for_world(world)
        .unwrap()
        .root()
        .unwrap()
}

pub(crate) fn actual_world_initial_fixture() -> (
    World,
    InitialActivationTrustV1,
    VerifiedFormalReadAnchorV1,
    FormalQualifiedCommitProofV1,
) {
    actual_world_initial_fixture_with_execution_policy(h(50))
}

pub(crate) fn actual_world_initial_fixture_with_execution_policy(
    execution_policy_digest: String,
) -> (
    World,
    InitialActivationTrustV1,
    VerifiedFormalReadAnchorV1,
    FormalQualifiedCommitProofV1,
) {
    actual_world_initial_fixture_from_world(
        oasis7_runtime::formal_read_fixtures::default_bound_fixture_world(),
        execution_policy_digest,
    )
}

/// Qualify the supplied actual test World, including its current manifest and audiences.
pub(crate) fn actual_world_initial_fixture_from_world(
    original: World,
    execution_policy_digest: String,
) -> (
    World,
    InitialActivationTrustV1,
    VerifiedFormalReadAnchorV1,
    FormalQualifiedCommitProofV1,
) {
    oasis7_runtime::formal_read_fixtures::actual_world_initial_fixture_from_world_with_projection_root(
        original,
        execution_policy_digest,
        world_service_projection_root,
    )
}

pub(crate) fn projection(world: &World) -> WorldServiceProjection {
    crate::projection::from_formal_committed_world(world, None, "").unwrap()
}

/// Actual restored World cuts with test-authority light envelopes. This helper
/// does not exercise the production executor or certify endpoint key custody.
pub(crate) fn actual_world_successor_fixture(
    parent: &VerifiedFormalReadAnchorV1,
    world: World,
) -> (
    World,
    VerifiedFormalReadAnchorV1,
    FormalQualifiedCommitProofV1,
) {
    oasis7_runtime::formal_read_fixtures::actual_world_successor_fixture_with_projection_root(
        parent,
        world,
        None,
        world_service_projection_root,
    )
}

pub(crate) fn commit_ref(
    anchor: &VerifiedFormalReadAnchorV1,
    projection: &WorldServiceProjection,
) -> oasis7_client_api::world_service::CommitRef {
    use oasis7_client_api::world_service::*;
    let binding = projection.runtime_binding.as_ref().unwrap();
    let header = projection.formal_commit_header.as_ref().unwrap();
    let record = anchor.head().record();
    CommitRef {
        world: WorldIdentity {
            world_id: record.world.world_id.clone(),
            genesis_digest: record.world.genesis_digest.clone(),
        },
        position: record.position,
        execution_block_hash: record.record_id().unwrap(),
        state_root_ref: record.after_state_root.clone(),
        binding: ExecutionBinding {
            provider_world_id: binding.world_id.clone(),
            branch_id: binding.branch_id.clone(),
            finality_ref: authority::request_digest(
                "finality",
                &(
                    binding.finality_epoch,
                    &binding.finality_status,
                    &binding.finality_block_hash,
                ),
            )
            .unwrap(),
            reorg_generation: binding.reorg_epoch,
            governing_manifest_ref: binding.runtime_manifest_hash.to_string(),
            authority_generation: header.authority_generation,
            permission_generation: header.permission_generation,
        },
    }
}
