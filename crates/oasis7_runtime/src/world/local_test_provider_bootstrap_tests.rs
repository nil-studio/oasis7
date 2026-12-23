use super::*;
use crate::{Action, ReleaseSecurityPolicy};
use oasis7_agent_api::world_action::GeoPos;

fn config() -> LocalTestProviderAuthorityConfig {
    let mut config = LocalTestProviderAuthorityConfig::hosted_public_join(
        "starter-agent-0",
        "local-test-player-0",
        "blake3:1111111111111111111111111111111111111111111111111111111111111111",
    );
    config
        .presenter
        .session_id
        .replace("hosted-session-local-test".to_string());
    config
}

fn artifact() -> LocalTestProviderModuleArtifact {
    LocalTestProviderModuleArtifact {
        wasm_bytes: b"not-a-wasm-artifact".to_vec(),
        source_hash: super::super::super::util::sha256_hex(
            b"oasis7-local-test-provider-module-source-v1",
        ),
        build_manifest_hash: super::super::super::util::sha256_hex(
            b"oasis7-local-test-provider-module-build-v1",
        ),
    }
}

#[test]
fn hosted_session_is_accepted_as_session_semantics_but_production_world_is_rejected() {
    let mut world = World::new_production_hardened();
    world.submit_action(Action::RegisterAgent {
        agent_id: "starter-agent-0".to_string(),
        pos: GeoPos::new(0, 0, 0),
    });
    world.step().expect("register local test agent");
    world
        .bind_cognition_runtime(
            "live-formal-release-default",
            "main",
            0,
            Some(config().finality_block_hash.clone()),
            "pending",
            0,
        )
        .expect("bind runtime");
    let error = world
        .initialize_local_test_provider_authority(config(), artifact())
        .expect_err("production-hardened world must reject local authority");
    assert!(format!("{error:?}").contains("release security policy"));
}

#[test]
fn release_policy_guard_does_not_accept_remote_storage_profile() {
    let world = World::new_with_release_security_policy(ReleaseSecurityPolicy::default());
    let mut config = config();
    config.storage_profile = StorageProfile::ReleaseDefault;
    let error = validate_local_test_config(&world, &config, &artifact())
        .expect_err("release profile must be rejected");
    assert!(format!("{error:?}").contains("DevLocal storage profile"));
}

#[test]
fn local_main_token_funding_rejects_production_world() {
    let mut world = World::new_production_hardened();
    let error = world
        .initialize_local_test_main_token_funding(&config())
        .expect_err("production world must reject local funding");
    assert!(format!("{error:?}").contains("release security policy"));
}

#[test]
fn local_provider_replay_reuses_receipt_without_duplicate_events() {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "starter-agent-0".to_string(),
        pos: GeoPos::new(0, 0, 0),
    });
    world.step().expect("register local test agent");

    let config = config();
    let artifact = artifact();
    let wasm_hash = world
        .install_local_test_provider_module(&config, &artifact)
        .expect("install local test module before Runtime binding");
    world
        .bind_cognition_runtime(
            "live-formal-release-default",
            "main",
            0,
            Some(config.finality_block_hash.clone()),
            "pending",
            0,
        )
        .expect("bind Runtime");

    let first = world
        .initialize_local_test_provider_authority(config.clone(), artifact.clone())
        .expect("initialize local authority");
    assert_eq!(
        world
            .current_cognition_runtime_binding()
            .expect("promoted Runtime binding")
            .finality_status,
        "verified"
    );
    let event_count = world.journal.events.len();
    let replay = world
        .initialize_local_test_provider_authority(config, artifact)
        .expect("replay local authority");

    assert_eq!(first.wasm_hash, wasm_hash);
    assert_eq!(replay, first);
    assert_eq!(world.journal.events.len(), event_count);
}
