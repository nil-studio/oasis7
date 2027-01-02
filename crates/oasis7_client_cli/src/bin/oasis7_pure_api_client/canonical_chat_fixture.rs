use super::*;
use oasis7_client_api::world_service::{CommitRef, ExecutionBinding};
use oasis7_runtime::{Action, World};
#[cfg(unix)]
use std::sync::atomic::Ordering;

pub(super) fn world_fixture() -> (World, String, WorldIdentity, CommitRef) {
    let private = hex::encode([73; 32]);
    let key = authority::sign_read_request("fixture", (), &private)
        .unwrap()
        .subject_public_key;
    let mut world = oasis7_runtime_world_host::world::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "agent-0".into(),
        pos: oasis7_simulator::GeoPos::new(0, 0, 0),
    });
    world.step().unwrap();
    world.submit_action(
        oasis7_runtime_world_host::gameplay_actions::claim_starter_oc_action(
            "agent-0".into(),
            "owner".into(),
            Some(key),
        ),
    );
    world.step().unwrap();
    world
        .install_capability_agent_identity("agent-0", "owner", 1)
        .unwrap();
    world
        .bind_cognition_runtime("canonical-cli-fixture", "main", 0, None, "pending", 0)
        .unwrap();
    let identity = WorldIdentity {
        world_id: "canonical-cli-fixture".into(),
        genesis_digest: "fixture".into(),
    };
    let commit = CommitRef {
        world: identity.clone(),
        binding: ExecutionBinding {
            provider_world_id: identity.world_id.clone(),
            branch_id: "main".into(),
            finality_ref: "fixture".into(),
            reorg_generation: 0,
            governing_manifest_ref: "fixture".into(),
            authority_generation: 1,
            permission_generation: 1,
        },
        position: 2,
        execution_block_hash: "fixture".into(),
        state_root_ref: "fixture".into(),
    };
    (world, private, identity, commit)
}

#[cfg(unix)]
pub(super) fn private_state_dir() -> std::path::PathBuf {
    use std::os::unix::fs::DirBuilderExt;
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
        "oasis7-cli-state-fixture-{}-{}-{}",
        std::process::id(),
        next_u64_id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .unwrap();
    root
}
