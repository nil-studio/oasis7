use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use super::super::node_points_observation::measure_directory_storage_bytes;
use oasis7_proto::storage_profile::StorageProfile;

use super::super::{
    EXECUTION_BRIDGE_RETENTION_DEGRADED_MARKER, EXECUTION_BRIDGE_RETENTION_IN_PROGRESS_MARKER,
    RuntimePaths,
};
use super::{
    ExecutionRefCountCache, collect_storage_metrics, init_shared_storage_metrics,
    refresh_shared_storage_metrics, snapshot_storage_metrics,
    update_shared_storage_metrics_degraded_reason,
};

fn temp_dir(label: &str) -> PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("duration")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "oasis7_storage_metrics_{label}_{}_{}",
        std::process::id(),
        unique
    ));
    fs::create_dir_all(dir.as_path()).expect("create temp dir");
    dir
}

fn write_blob(root: &Path, hash: &str) {
    let blobs_dir = root.join("blobs");
    fs::create_dir_all(blobs_dir.as_path()).expect("create blobs dir");
    fs::write(blobs_dir.join(format!("{hash}.blob")), hash.as_bytes()).expect("write blob");
}

#[test]
fn storage_bytes_by_dir_matches_independent_measurements_for_nested_and_override_roots() {
    let sandbox = temp_dir("storage-bytes-parity");
    let runtime_root = sandbox.join("runtime");
    let replication_root = sandbox.join("replication-override");
    let paths = RuntimePaths {
        runtime_root: runtime_root.clone(),
        execution_bridge_state_path: runtime_root.join("bridge-state.json"),
        execution_world_dir: runtime_root.join("reward-runtime-execution-world"),
        execution_records_dir: runtime_root.join("reward-runtime-execution-records"),
        storage_root: runtime_root.join("store"),
        replication_root: replication_root.clone(),
        reward_runtime_state_path: runtime_root.join("reward-runtime-state.json"),
        reward_runtime_distfs_probe_state_path: runtime_root
            .join("reward-runtime-distfs-probe-state.json"),
        reward_runtime_report_dir: runtime_root.join("reward-runtime-report"),
        reward_runtime_storage_metrics_path: runtime_root
            .join("reward-runtime-storage-metrics.json"),
    };
    for (path, bytes) in [
        (runtime_root.join("runtime.bin"), 3),
        (paths.execution_world_dir.join("world.bin"), 5),
        (paths.execution_records_dir.join("records.bin"), 7),
        (paths.storage_root.join("store.bin"), 11),
        (paths.reward_runtime_report_dir.join("report.bin"), 13),
        (replication_root.join("replication.bin"), 17),
    ] {
        fs::create_dir_all(path.parent().expect("parent")).expect("create metric parent");
        fs::write(path, vec![0_u8; bytes]).expect("write metric file");
    }

    let actual = super::collect_storage_bytes_by_dir(&paths);
    let expected = BTreeMap::from([
        (
            "runtime_root".to_string(),
            measure_directory_storage_bytes(paths.runtime_root.as_path()),
        ),
        (
            "execution_world_dir".to_string(),
            measure_directory_storage_bytes(paths.execution_world_dir.as_path()),
        ),
        (
            "execution_records_dir".to_string(),
            measure_directory_storage_bytes(paths.execution_records_dir.as_path()),
        ),
        (
            "execution_store_root".to_string(),
            measure_directory_storage_bytes(paths.storage_root.as_path()),
        ),
        (
            "reward_runtime_report_dir".to_string(),
            measure_directory_storage_bytes(paths.reward_runtime_report_dir.as_path()),
        ),
        (
            "replication_root".to_string(),
            measure_directory_storage_bytes(paths.replication_root.as_path()),
        ),
    ]);
    assert_eq!(actual, expected);

    let _ = fs::remove_dir_all(sandbox);
}

#[test]
fn collect_storage_metrics_reports_storage_snapshot() {
    let root = temp_dir("collect");
    let paths = RuntimePaths {
        runtime_root: root.clone(),
        execution_bridge_state_path: root.join("bridge-state.json"),
        execution_world_dir: root.join("reward-runtime-execution-world"),
        execution_records_dir: root.join("reward-runtime-execution-records"),
        storage_root: root.join("store"),
        replication_root: root.join("replication"),
        reward_runtime_state_path: root.join("reward-runtime-state.json"),
        reward_runtime_distfs_probe_state_path: root.join("reward-runtime-distfs-probe-state.json"),
        reward_runtime_report_dir: root.join("reward-runtime-report"),
        reward_runtime_storage_metrics_path: root.join("reward-runtime-storage-metrics.json"),
    };
    fs::create_dir_all(
        paths
            .execution_world_dir
            .join(".distfs-state/sidecar-generations"),
    )
    .expect("create sidecar index dir");
    fs::create_dir_all(
        paths
            .execution_records_dir
            .join("checkpoints/00000000000000000002"),
    )
    .expect("create checkpoints dir");
    fs::create_dir_all(paths.reward_runtime_report_dir.as_path()).expect("create report dir");

    fs::write(
        paths
            .execution_records_dir
            .join("00000000000000000001.json"),
        r#"{"latest_state_ref":"cas:a","snapshot_ref":"cas:b","journal_ref":"cas:c"}"#,
    )
    .expect("write record 1");
    fs::write(
        paths
            .execution_records_dir
            .join("00000000000000000002.json"),
        r#"{"latest_state_ref":"cas:d","commit_log_ref":"cas:e"}"#,
    )
    .expect("write record 2");
    fs::write(
        paths.execution_records_dir.join("latest.json"),
        r#"{"latest_state_ref":"cas:d"}"#,
    )
    .expect("write latest record");
    fs::write(
        paths
            .execution_records_dir
            .join("checkpoints/00000000000000000002/manifest.json"),
        r#"{"snapshot_ref":"cas:f","journal_ref":"cas:g"}"#,
    )
    .expect("write checkpoint manifest");

    let sidecar_index = r#"{
  "latest_generation": "g2",
  "rollback_safe_generation": "g1",
  "generations": {
    "g1": {"pinned_blob_hashes": ["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"]},
    "g2": {"pinned_blob_hashes": ["bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"]}
  },
  "last_gc_result": {
    "status": "success",
    "updated_at_ms": 1700000000000,
    "error": null
  }
}"#;
    fs::write(
        paths
            .execution_world_dir
            .join(".distfs-state/sidecar-generations/index.json"),
        sidecar_index,
    )
    .expect("write sidecar index");

    write_blob(
        paths.storage_root.as_path(),
        "1111111111111111111111111111111111111111111111111111111111111111",
    );
    write_blob(
        paths.storage_root.as_path(),
        "2222222222222222222222222222222222222222222222222222222222222222",
    );
    write_blob(
        paths.execution_world_dir.join(".distfs-state").as_path(),
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    );
    write_blob(
        paths.execution_world_dir.join(".distfs-state").as_path(),
        "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
    );
    write_blob(
        paths.execution_world_dir.join(".distfs-state").as_path(),
        "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
    );
    write_blob(
        paths.execution_world_dir.join(".distfs-state").as_path(),
        "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd",
    );
    write_blob(
        paths.replication_root.as_path(),
        "9999999999999999999999999999999999999999999999999999999999999999",
    );

    let mut cache = ExecutionRefCountCache::default();
    let snapshot =
        collect_storage_metrics(&paths, StorageProfile::ReleaseDefault, None, &mut cache);
    assert_eq!(snapshot.storage_profile, "release_default");
    assert_eq!(
        snapshot.effective_budget.profile,
        StorageProfile::ReleaseDefault
    );
    assert_eq!(snapshot.retained_heights, vec![1, 2]);
    assert_eq!(snapshot.checkpoint_count, 1);
    assert_eq!(snapshot.replay_summary.retained_height_count, 2);
    assert_eq!(snapshot.replay_summary.latest_checkpoint_height, Some(2));
    assert_eq!(snapshot.replay_summary.mode, "checkpoint_plus_log");
    assert_eq!(snapshot.pin_count, 3);
    assert_eq!(snapshot.orphan_blob_count, 1);
    assert_eq!(snapshot.last_gc_result, "success");
    assert_eq!(snapshot.last_gc_at_ms, Some(1_700_000_000_000));
    assert_eq!(snapshot.ref_count, 7);
    assert!(
        snapshot
            .bytes_by_dir
            .get("runtime_root")
            .copied()
            .unwrap_or_default()
            > 0
    );
    assert_eq!(
        snapshot.blob_counts.get("execution_store_blobs").copied(),
        Some(2)
    );
    assert_eq!(
        snapshot.blob_counts.get("execution_sidecar_blobs").copied(),
        Some(4)
    );
    assert_eq!(
        snapshot.blob_counts.get("replication_blobs").copied(),
        Some(1)
    );
}

#[test]
fn collect_storage_metrics_sidecar_orphan_recovers_after_successful_save() {
    let root = temp_dir("sidecar-orphan-recovery");
    let paths = RuntimePaths {
        runtime_root: root.clone(),
        execution_bridge_state_path: root.join("bridge-state.json"),
        execution_world_dir: root.join("reward-runtime-execution-world"),
        execution_records_dir: root.join("reward-runtime-execution-records"),
        storage_root: root.join("store"),
        replication_root: root.join("replication"),
        reward_runtime_state_path: root.join("reward-runtime-state.json"),
        reward_runtime_distfs_probe_state_path: root.join("reward-runtime-distfs-probe-state.json"),
        reward_runtime_report_dir: root.join("reward-runtime-report"),
        reward_runtime_storage_metrics_path: root.join("reward-runtime-storage-metrics.json"),
    };
    fs::create_dir_all(paths.execution_world_dir.as_path()).expect("create execution world dir");

    let world = oasis7_runtime_world_host::world::new();
    world
        .save_to_dir(paths.execution_world_dir.as_path())
        .expect("initial save should succeed");

    let sidecar_root = paths.execution_world_dir.join(".distfs-state");
    write_blob(
        sidecar_root.as_path(),
        "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
    );

    let mut cache = ExecutionRefCountCache::default();
    let before_recovery =
        collect_storage_metrics(&paths, StorageProfile::ReleaseDefault, None, &mut cache);
    assert!(before_recovery.orphan_blob_count > 0);

    world
        .save_to_dir(paths.execution_world_dir.as_path())
        .expect("save should sweep injected orphan");

    let recovered =
        collect_storage_metrics(&paths, StorageProfile::ReleaseDefault, None, &mut cache);
    assert_eq!(recovered.orphan_blob_count, 0);
    assert_eq!(recovered.last_gc_result, "success");
    assert!(recovered.pin_count > 0);

    let _ = fs::remove_dir_all(root);
}

#[test]
fn refresh_shared_storage_metrics_writes_state_file() {
    let root = temp_dir("persist");
    let paths = RuntimePaths {
        runtime_root: root.clone(),
        execution_bridge_state_path: root.join("bridge-state.json"),
        execution_world_dir: root.join("reward-runtime-execution-world"),
        execution_records_dir: root.join("reward-runtime-execution-records"),
        storage_root: root.join("store"),
        replication_root: root.join("replication"),
        reward_runtime_state_path: root.join("reward-runtime-state.json"),
        reward_runtime_distfs_probe_state_path: root.join("reward-runtime-distfs-probe-state.json"),
        reward_runtime_report_dir: root.join("reward-runtime-report"),
        reward_runtime_storage_metrics_path: root.join("reward-runtime-storage-metrics.json"),
    };
    let shared = init_shared_storage_metrics(StorageProfile::DevLocal);
    let snapshot = refresh_shared_storage_metrics(
        &shared,
        &paths,
        StorageProfile::DevLocal,
        Some("runtime degraded".to_string()),
    )
    .expect("refresh should persist storage metrics");
    let bytes = fs::read(paths.reward_runtime_storage_metrics_path.as_path())
        .expect("read storage metrics state file");
    let text = String::from_utf8(bytes).expect("utf8");
    assert!(text.contains("dev_local"));
    assert!(text.contains("runtime degraded"));
    assert!(text.contains("effective_budget"));
    assert!(text.contains("replay_summary"));
    assert_eq!(
        snapshot.degraded_reason,
        Some("runtime degraded".to_string())
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn update_shared_storage_metrics_degraded_reason_updates_cached_snapshot() {
    let shared = init_shared_storage_metrics(StorageProfile::DevLocal);
    {
        let mut locked = shared.lock().expect("lock shared metrics");
        locked.storage_collection_degraded_reason = Some("storage degraded".to_string());
        locked.snapshot.degraded_reason = Some("storage degraded".to_string());
    }
    update_shared_storage_metrics_degraded_reason(&shared, Some("runtime degraded".to_string()))
        .expect("degraded reason update should succeed");
    let snapshot = snapshot_storage_metrics(&shared);
    assert_eq!(
        snapshot.degraded_reason.as_deref(),
        Some("storage degraded; runtime degraded")
    );

    update_shared_storage_metrics_degraded_reason(&shared, None)
        .expect("degraded reason clear should succeed");
    let snapshot = snapshot_storage_metrics(&shared);
    assert_eq!(
        snapshot.degraded_reason.as_deref(),
        Some("storage degraded")
    );
}

#[test]
fn retention_degraded_marker_is_reported_by_storage_metrics() {
    let root = temp_dir("retention-degraded-marker");
    let paths = RuntimePaths {
        runtime_root: root.clone(),
        execution_bridge_state_path: root.join("bridge-state.json"),
        execution_world_dir: root.join("reward-runtime-execution-world"),
        execution_records_dir: root.join("reward-runtime-execution-records"),
        storage_root: root.join("store"),
        replication_root: root.join("replication"),
        reward_runtime_state_path: root.join("reward-runtime-state.json"),
        reward_runtime_distfs_probe_state_path: root.join("reward-runtime-distfs-probe-state.json"),
        reward_runtime_report_dir: root.join("reward-runtime-report"),
        reward_runtime_storage_metrics_path: root.join("reward-runtime-storage-metrics.json"),
    };
    fs::create_dir_all(paths.execution_records_dir.as_path()).expect("create records dir");
    fs::write(
        paths
            .execution_records_dir
            .join(EXECUTION_BRIDGE_RETENTION_IN_PROGRESS_MARKER),
        b"healthy maintenance\n",
    )
    .expect("write in-progress marker");

    let mut cache = ExecutionRefCountCache::default();
    let healthy_snapshot =
        collect_storage_metrics(&paths, StorageProfile::ReleaseDefault, None, &mut cache);
    assert_eq!(
        healthy_snapshot.degraded_reason, None,
        "active healthy maintenance must not be reported as persistent degradation"
    );
    fs::remove_file(
        paths
            .execution_records_dir
            .join(EXECUTION_BRIDGE_RETENTION_IN_PROGRESS_MARKER),
    )
    .expect("remove in-progress marker");
    fs::write(
        paths
            .execution_records_dir
            .join(EXECUTION_BRIDGE_RETENTION_DEGRADED_MARKER),
        b"retention interrupted\n",
    )
    .expect("write retention marker");

    let snapshot =
        collect_storage_metrics(&paths, StorageProfile::ReleaseDefault, None, &mut cache);
    assert_eq!(
        snapshot.degraded_reason.as_deref(),
        Some("execution retention reconciliation pending")
    );

    let _ = fs::remove_dir_all(root);
}

#[test]
fn collect_storage_metrics_reuses_ref_count_cache_for_unchanged_records() {
    let root = temp_dir("ref-cache");
    let paths = RuntimePaths {
        runtime_root: root.clone(),
        execution_bridge_state_path: root.join("bridge-state.json"),
        execution_world_dir: root.join("reward-runtime-execution-world"),
        execution_records_dir: root.join("reward-runtime-execution-records"),
        storage_root: root.join("store"),
        replication_root: root.join("replication"),
        reward_runtime_state_path: root.join("reward-runtime-state.json"),
        reward_runtime_distfs_probe_state_path: root.join("reward-runtime-distfs-probe-state.json"),
        reward_runtime_report_dir: root.join("reward-runtime-report"),
        reward_runtime_storage_metrics_path: root.join("reward-runtime-storage-metrics.json"),
    };
    fs::create_dir_all(paths.execution_records_dir.as_path()).expect("create records dir");

    fs::write(
        paths
            .execution_records_dir
            .join("00000000000000000001.json"),
        r#"{"latest_state_ref":"cas:a","snapshot_ref":"cas:b"}"#,
    )
    .expect("write record 1");

    let mut cache = ExecutionRefCountCache::default();
    let first = collect_storage_metrics(&paths, StorageProfile::ReleaseDefault, None, &mut cache);
    assert_eq!(first.ref_count, 2);
    assert_eq!(cache.record_ref_counts.len(), 1);

    fs::write(
        paths
            .execution_records_dir
            .join("00000000000000000002.json"),
        r#"{"journal_ref":"cas:c","commit_log_ref":"cas:d","nested":{"module_ref":"cas:e"}}"#,
    )
    .expect("write record 2");

    let second = collect_storage_metrics(&paths, StorageProfile::ReleaseDefault, None, &mut cache);
    assert_eq!(second.ref_count, 5);
    assert_eq!(cache.record_ref_counts.len(), 2);
    assert_eq!(
        cache.record_ref_counts.get(&1).map(|entry| entry.ref_count),
        Some(2)
    );
    assert_eq!(
        cache.record_ref_counts.get(&2).map(|entry| entry.ref_count),
        Some(3)
    );

    fs::remove_file(
        paths
            .execution_records_dir
            .join("00000000000000000001.json"),
    )
    .expect("remove record 1");

    let third = collect_storage_metrics(&paths, StorageProfile::ReleaseDefault, None, &mut cache);
    assert_eq!(third.ref_count, 3);
    assert_eq!(cache.record_ref_counts.len(), 1);
    assert_eq!(
        cache.record_ref_counts.get(&2).map(|entry| entry.ref_count),
        Some(3)
    );

    let _ = fs::remove_dir_all(root);
}

#[test]
fn collect_storage_metrics_refreshes_cached_ref_count_after_in_place_record_update() {
    let root = temp_dir("ref-cache-in-place-update");
    let paths = RuntimePaths {
        runtime_root: root.clone(),
        execution_bridge_state_path: root.join("bridge-state.json"),
        execution_world_dir: root.join("reward-runtime-execution-world"),
        execution_records_dir: root.join("reward-runtime-execution-records"),
        storage_root: root.join("store"),
        replication_root: root.join("replication"),
        reward_runtime_state_path: root.join("reward-runtime-state.json"),
        reward_runtime_distfs_probe_state_path: root.join("reward-runtime-distfs-probe-state.json"),
        reward_runtime_report_dir: root.join("reward-runtime-report"),
        reward_runtime_storage_metrics_path: root.join("reward-runtime-storage-metrics.json"),
    };
    fs::create_dir_all(paths.execution_records_dir.as_path()).expect("create records dir");

    let record_path = paths
        .execution_records_dir
        .join("00000000000000000032.json");
    fs::write(
        record_path.as_path(),
        r#"{"latest_state_ref":"cas:a","snapshot_ref":"cas:b","checkpoint_ref":"checkpoint:32"}"#,
    )
    .expect("write initial record");

    let mut cache = ExecutionRefCountCache::default();
    let first = collect_storage_metrics(&paths, StorageProfile::ReleaseDefault, None, &mut cache);
    assert_eq!(first.ref_count, 3);
    assert_eq!(
        cache
            .record_ref_counts
            .get(&32)
            .map(|entry| entry.ref_count),
        Some(3)
    );

    std::thread::sleep(std::time::Duration::from_millis(5));
    fs::write(
        record_path.as_path(),
        r#"{"latest_state_ref":"cas:a","snapshot_ref":"cas:b"}"#,
    )
    .expect("rewrite record without checkpoint ref");

    let second = collect_storage_metrics(&paths, StorageProfile::ReleaseDefault, None, &mut cache);
    assert_eq!(second.ref_count, 2);
    assert_eq!(
        cache
            .record_ref_counts
            .get(&32)
            .map(|entry| entry.ref_count),
        Some(2)
    );

    let _ = fs::remove_dir_all(root);
}
