//! Actual Runtime mutation with the existing formal-read test authority identity.
//! Local cryptographic authorities are not external finality/deployment evidence.
pub(super) use crate::task_cleanup_v2_observation::tests::fixture::begin;
use crate::task_cleanup_v2_observation::tests::fixture::{
    CleanupFixtureIdentity, build_cleanup_fixture,
};
use oasis7_agent_api::game::GameTaskRevokeAndCloseV2;
use oasis7_client_api::world_service::SignedReadRequest;
use oasis7_runtime::World;

pub(super) fn fixture() -> (World, SignedReadRequest<GameTaskRevokeAndCloseV2>, String) {
    let genesis = crate::formal_read_fixtures::h(8);
    let runtime_manifest = crate::formal_read_fixtures::h(10);
    let governance_manifest = crate::formal_read_fixtures::h(11);
    build_cleanup_fixture(CleanupFixtureIdentity {
        world_id: "formal-fixture-world",
        chain_id: "formal-fixture-chain",
        genesis_digest: &genesis,
        runtime_manifest_hash: &runtime_manifest,
        governance_manifest_hash: &governance_manifest,
    })
}
