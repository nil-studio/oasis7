#[test]
fn failed_descriptor_reports_stdout_and_bounds_both_streams() {
    assert_eq!(
        super::descriptor_failure_diagnostic(b"", b"unproven World"),
        "unproven World"
    );
    assert_eq!(
        super::descriptor_failure_diagnostic(b"stderr", b"stdout"),
        "stderr\nstdout"
    );
    let large = "世".repeat(2048);
    let bounded = super::descriptor_failure_diagnostic(large.as_bytes(), b"stdout");
    assert!(bounded.len() <= 1024);
    assert!(!bounded.is_empty());
}

use super::*;
use oasis7_client_api::world_service::WorldIdentity;

fn cut(position: u64, seed: u8) -> FormalFullSyncCutV1 {
    let hash = hex::encode([seed; 32]);
    FormalFullSyncCutV1 {
        world: WorldIdentity {
            world_id: "world-a".into(),
            genesis_digest: hex::encode([1; 32]),
        },
        chain_id: "chain-a".into(),
        position,
        record_id: hash.clone(),
        after_state_root: hex::encode([2; 32]),
        active_authority_id: hex::encode([3; 32]),
        finalizing_authority_id: hex::encode([4; 32]),
        authority_epoch: 1,
    }
}

fn descriptor(
    cut: &FormalFullSyncCutV1,
    executable_sha256: &str,
    config_path: &Path,
    data_dir: &Path,
    minimum_cut: Option<&FormalFullSyncCutV1>,
    minimum_sha256: Option<&str>,
) -> Value {
    serde_json::json!({
        "api_version": DESCRIPTOR_API,
        "executable_sha256": executable_sha256,
        "config_path": config_path.display().to_string(),
        "config_digest": "node-config-digest",
        "config_sha256": "node-config-file-sha256",
        "data_dir": data_dir.display().to_string(),
        "runtime_profile": "formal_full_state_sync_read_only_v1",
        "world_id": cut.world.world_id,
        "chain_id": cut.chain_id,
        "minimum_full_sync_cut_sha256": minimum_sha256,
        "software_formats": {
            "local_status": {
                "api_version": "oasis7.formal-full-sync-status/v1",
                "read_versions": [1],
                "write_version": 1
            },
            "external_checkpoint_and_replay_history": {
                "history_head_schema": 1,
                "history_manifest_schema": 1,
                "page_api": "oasis7.formal-world-read-history-page/v1"
            }
        },
        "stored_state_probe": {
            "state": "verified",
            "history_head_verified": true,
            "origin_cut": cut,
            "current_cut": cut,
            "minimum_cut": minimum_cut,
            "minimum_cut_verified": minimum_cut.is_some()
        }
    })
}

fn plan_with_minimum() -> RuntimeCompatibilityPlanV1 {
    let cut = cut(7, 7);
    let encoded = serde_json::to_vec_pretty(&cut).unwrap();
    let minimum_sha256 = hex::encode(Sha256::digest(&encoded));
    let config_path = PathBuf::from("/tmp/node.json");
    let data_dir = PathBuf::from("/tmp/node-data");
    let prior = descriptor(
        &cut,
        &hex::encode([5; 32]),
        &config_path,
        &data_dir,
        None,
        None,
    );
    let candidate = descriptor(
        &cut,
        &hex::encode([6; 32]),
        &config_path,
        &data_dir,
        Some(&cut),
        Some(&minimum_sha256),
    );
    RuntimeCompatibilityPlanV1 {
        api_version: PLAN_API.into(),
        profile: LOCAL_NATIVE_PROFILE.into(),
        operation_id: "stage-7".into(),
        config_path,
        data_dir,
        prior_runtime_path: PathBuf::from("/tmp/prior-runtime"),
        prior_runtime_sha256: hex::encode([5; 32]),
        prior_descriptor_sha256: io::digest(&prior).unwrap(),
        prior_descriptor: prior,
        candidate_runtime_path: PathBuf::from("/tmp/candidate-runtime"),
        candidate_runtime_sha256: hex::encode([6; 32]),
        candidate_descriptor_sha256: io::digest(&candidate).unwrap(),
        candidate_descriptor: candidate,
        minimum_full_sync_cut: Some(cut),
        minimum_full_sync_cut_sha256: Some(minimum_sha256),
        minimum_full_sync_cut_bytes: Some(
            String::from_utf8(encoded).expect("minimum cut JSON is UTF-8"),
        ),
    }
}

#[test]
fn immutable_minimum_cut_is_bound_to_prior_and_candidate_descriptors() {
    let mut plan = plan_with_minimum();
    validate_plan(&plan).expect("exact minimum cut is a valid compatibility plan");

    let substituted = cut(7, 8);
    let bytes = serde_json::to_vec_pretty(&substituted).unwrap();
    plan.minimum_full_sync_cut = Some(substituted);
    plan.minimum_full_sync_cut_sha256 = Some(hex::encode(Sha256::digest(bytes)));
    assert!(
        validate_plan(&plan).is_err(),
        "changing the staged cut cannot be reconciled with executable descriptors"
    );
}

#[test]
fn same_position_requires_the_exact_formal_cut() {
    let first = cut(4, 1);
    let conflict = cut(4, 2);
    let later = cut(5, 3);
    let first = serde_json::to_value(first).unwrap();
    let conflict = serde_json::to_value(conflict).unwrap();
    let later = serde_json::to_value(later).unwrap();

    assert!(!cut_is_at_or_after(&first, &conflict).unwrap());
    assert!(cut_is_at_or_after(&first, &first).unwrap());
    assert!(cut_is_at_or_after(&first, &later).unwrap());
}
