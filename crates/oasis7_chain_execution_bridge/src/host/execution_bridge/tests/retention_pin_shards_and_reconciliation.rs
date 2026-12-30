use super::super::super::checkpoint::{
    persist_execution_checkpoint_manifest, run_execution_bridge_incremental_retention_maintenance,
    sync_execution_bridge_pin_set,
};
use super::*;
use std::collections::BTreeSet;

#[test]
fn steady_state_retention_removes_evicted_record_pin_shards() {
    let dir = temp_dir("execution-driver-record-pin-shard-window");
    let state_path = dir.join("state.json");
    let world_dir = dir.join("world");
    let records_dir = dir.join("records");
    let storage_root = dir.join("store");
    let mut storage_profile = StorageProfileConfig::for_profile(StorageProfile::ReleaseDefault);
    storage_profile.execution_hot_head_heights = 2;
    storage_profile.execution_checkpoint_interval = 2;
    storage_profile.execution_checkpoint_keep = 2;
    let mut driver = NodeRuntimeExecutionDriver::new_with_storage_profile(
        state_path,
        world_dir,
        records_dir,
        storage_root.clone(),
        &storage_profile,
    )
    .expect("driver");
    let empty_action_root = compute_consensus_action_root(&[]).expect("empty action root");

    for height in 1..=6 {
        driver
            .on_commit(NodeExecutionCommitContext {
                world_id: "w1".to_string(),
                node_id: "node-a".to_string(),
                proposer_id: "node-a".to_string(),
                height,
                slot: height.saturating_sub(1),
                epoch: 0,
                node_block_hash: format!("node-h{height}"),
                action_root: empty_action_root.clone(),
                committed_actions: Vec::new(),
                committed_at_unix_ms: height as i64 * 1_000,
            })
            .expect("steady-state commit");
    }

    let scope_dir = storage_root.join("pin_scopes").join("execution_bridge_v1");
    assert!(!scope_dir.join("record-00000000000000000001.json").exists());
    assert!(!scope_dir.join("record-00000000000000000002.json").exists());
    assert!(scope_dir.join("record-00000000000000000003.json").exists());
    assert!(scope_dir.join("record-00000000000000000006.json").exists());

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn checkpoint_gc_removes_every_pin_shard_pruned_after_keep_reduction() {
    let dir = temp_dir("execution-checkpoint-pin-shard-keep-reduction");
    let records_dir = dir.join("records");
    let store = LocalCasStore::new(dir.join("store"));
    fs::create_dir_all(records_dir.as_path()).expect("create records dir");

    for height in [2, 4, 6] {
        let predecessor = persist_test_execution_record_with_store_refs(
            records_dir.as_path(),
            &store,
            height - 1,
        );
        persist_execution_bridge_record(records_dir.as_path(), &predecessor)
            .expect("persist checkpoint predecessor record");
        let mut record =
            persist_test_execution_record_with_store_refs(records_dir.as_path(), &store, height);
        record.checkpoint_ref =
            maybe_persist_execution_checkpoint_for_record(records_dir.as_path(), &record, 2, 3)
                .expect("persist checkpoint with larger keep");
        persist_execution_bridge_record(records_dir.as_path(), &record)
            .expect("persist checkpointed record");
        run_execution_bridge_incremental_retention_maintenance(
            records_dir.as_path(),
            &store,
            &record,
            64,
            2,
            3,
        )
        .expect("publish checkpoint pin shard");
    }

    let noncanonical_ref = store
        .put_bytes(b"noncanonical checkpoint shard")
        .expect("persist noncanonical shard blob");
    store
        .replace_pin_scope_shard(
            "execution_bridge_v1",
            "checkpoint-1",
            &BTreeSet::from([noncanonical_ref.clone()]),
        )
        .expect("publish noncanonical checkpoint-like shard");
    let unknown_ref = store
        .put_bytes(b"unknown external shard")
        .expect("persist unknown shard blob");
    store
        .replace_pin_scope_shard(
            "execution_bridge_v1",
            "external-owner",
            &BTreeSet::from([unknown_ref.clone()]),
        )
        .expect("publish unknown shard");

    let predecessor =
        persist_test_execution_record_with_store_refs(records_dir.as_path(), &store, 7);
    persist_execution_bridge_record(records_dir.as_path(), &predecessor)
        .expect("persist retained checkpoint predecessor record");
    let mut record =
        persist_test_execution_record_with_store_refs(records_dir.as_path(), &store, 8);
    record.checkpoint_ref =
        maybe_persist_execution_checkpoint_for_record(records_dir.as_path(), &record, 2, 1)
            .expect("persist checkpoint after keep reduction");
    persist_execution_bridge_record(records_dir.as_path(), &record)
        .expect("persist retained checkpoint record");
    run_execution_bridge_incremental_retention_maintenance(
        records_dir.as_path(),
        &store,
        &record,
        64,
        2,
        1,
    )
    .expect("prune stale checkpoint pin shards");

    let scope_dir = store.root().join("pin_scopes").join("execution_bridge_v1");
    for height in [2, 4, 6] {
        assert!(
            !scope_dir
                .join(format!("checkpoint-{height:020}.json"))
                .exists(),
            "checkpoint shard at height {height} survived keep reduction"
        );
    }
    assert!(
        scope_dir
            .join("checkpoint-00000000000000000008.json")
            .exists()
    );
    for (shard, content_ref) in [
        ("checkpoint-1", noncanonical_ref),
        ("external-owner", unknown_ref),
    ] {
        assert!(
            scope_dir.join(format!("{shard}.json")).exists(),
            "unknown shard {shard} was removed"
        );
        assert!(
            store
                .has(content_ref.as_str())
                .expect("check retained blob"),
            "blob pinned by unknown shard {shard} was pruned"
        );
    }

    let _ = fs::remove_dir_all(dir);
}

#[path = "retention_hot_window.rs"]
mod hot_window;

#[test]
fn incremental_retention_pin_shard_count_is_bounded_at_ten_thousand_heights() {
    let dir = temp_dir("execution-retention-pin-shard-scale");
    let records_dir = dir.join("records");
    let store = LocalCasStore::new(dir.join("store"));
    fs::create_dir_all(records_dir.as_path()).expect("create records dir");
    let mut record =
        persist_test_execution_record_with_store_refs(records_dir.as_path(), &store, 1);
    const HOT_WINDOW: u64 = 64;

    for height in 1..=10_000 {
        record.height = height;
        persist_execution_bridge_record(records_dir.as_path(), &record).expect("persist record");
        run_execution_bridge_incremental_retention_maintenance(
            records_dir.as_path(),
            &store,
            &record,
            HOT_WINDOW,
            64,
            8,
        )
        .expect("incremental retention");
    }

    let scope_dir = store.root().join("pin_scopes").join("execution_bridge_v1");
    let shard_count = fs::read_dir(scope_dir).expect("read pin scope").count();
    assert!(
        shard_count <= 64 * 8 + 63,
        "record pin shards exceeded the retained checkpoint span plus one cadence: {shard_count}"
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn retention_failure_schedules_in_process_full_reconciliation() {
    let dir = temp_dir("execution-driver-retention-reconcile-retry");
    let storage_root = dir.join("store");
    fs::create_dir_all(storage_root.as_path()).expect("create storage root");
    fs::write(
        storage_root.join("pin_scopes"),
        b"block pin scope directory",
    )
    .expect("block pin scope directory");
    let mut driver = NodeRuntimeExecutionDriver::new_with_storage_profile(
        dir.join("state.json"),
        dir.join("world"),
        dir.join("records"),
        storage_root.clone(),
        &StorageProfileConfig::for_profile(StorageProfile::ReleaseDefault),
    )
    .expect("driver");
    driver.checkpoint_interval_heights = 2;
    let empty_action_root = compute_consensus_action_root(&[]).expect("empty action root");
    let commit = |driver: &mut NodeRuntimeExecutionDriver, height: u64| {
        driver
            .on_commit(NodeExecutionCommitContext {
                world_id: "w1".to_string(),
                node_id: "node-a".to_string(),
                proposer_id: "node-a".to_string(),
                height,
                slot: height.saturating_sub(1),
                epoch: 0,
                node_block_hash: format!("node-h{height}"),
                action_root: empty_action_root.clone(),
                committed_actions: Vec::new(),
                committed_at_unix_ms: height as i64 * 1_000,
            })
            .expect("commit remains available when retention fails");
    };

    commit(&mut driver, 1);
    assert!(driver.retention_reconcile_pending);
    assert_eq!(driver.retention_reconcile_next_height, Some(3));

    commit(&mut driver, 2);
    assert!(driver.retention_reconcile_pending);
    assert_eq!(
        driver.retention_reconcile_next_height,
        Some(3),
        "bounded incremental failure must not postpone the scheduled full reconciliation"
    );

    commit(&mut driver, 3);
    assert!(driver.retention_reconcile_pending);
    assert_eq!(
        driver.retention_reconcile_next_height,
        Some(5),
        "failed full reconciliation must back off by one checkpoint cadence"
    );

    fs::remove_file(storage_root.join("pin_scopes")).expect("unblock pin scope directory");
    commit(&mut driver, 4);
    assert!(driver.retention_reconcile_pending);
    assert_eq!(driver.retention_reconcile_next_height, Some(5));

    commit(&mut driver, 5);
    assert!(!driver.retention_reconcile_pending);
    assert_eq!(driver.retention_reconcile_next_height, None);
    assert!(!dir.join("records/retention-degraded").exists());

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn retention_reconciliation_is_marker_driven_across_restart() {
    let dir = temp_dir("execution-driver-retention-marker-restart");
    let state_path = dir.join("state.json");
    let world_dir = dir.join("world");
    let records_dir = dir.join("records");
    let storage_root = dir.join("store");
    fs::create_dir_all(records_dir.as_path()).expect("create records dir");
    let state = ExecutionBridgeState {
        last_applied_committed_height: 10_000,
        ..ExecutionBridgeState::default()
    };

    let healthy = NodeRuntimeExecutionDriver::new_with_sandbox(
        state_path.clone(),
        world_dir.clone(),
        records_dir.clone(),
        storage_root.clone(),
        state.clone(),
        oasis7_runtime_world_host::world::new(),
        Box::new(FixedSandbox::succeed(ModuleOutput {
            new_state: None,
            effects: Vec::new(),
            emits: Vec::new(),
            tick_lifecycle: None,
            output_bytes: 0,
        })),
        32,
        64,
        8,
    );
    assert!(!healthy.retention_reconcile_pending);
    assert_eq!(healthy.retention_reconcile_next_height, None);

    fs::write(
        records_dir.join("retention-degraded"),
        b"interrupted retention\n",
    )
    .expect("write degraded marker");
    let degraded = NodeRuntimeExecutionDriver::new_with_sandbox(
        state_path,
        world_dir,
        records_dir,
        storage_root,
        state,
        oasis7_runtime_world_host::world::new(),
        Box::new(FixedSandbox::succeed(ModuleOutput {
            new_state: None,
            effects: Vec::new(),
            emits: Vec::new(),
            tick_lifecycle: None,
            output_bytes: 0,
        })),
        32,
        64,
        8,
    );
    assert!(degraded.retention_reconcile_pending);
    assert_eq!(degraded.retention_reconcile_next_height, Some(10_001));

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn interrupted_retention_transaction_is_promoted_on_production_startup() {
    let dir = temp_dir("execution-driver-retention-interrupted-startup");
    let records_dir = dir.join("records");
    let state_path = dir.join("state.json");
    let world_dir = dir.join("world");
    let storage_root = dir.join("store");
    let profile = StorageProfileConfig::for_profile(StorageProfile::ReleaseDefault);
    let mut driver = NodeRuntimeExecutionDriver::new_with_storage_profile(
        state_path.clone(),
        world_dir.clone(),
        records_dir.clone(),
        storage_root.clone(),
        &profile,
    )
    .expect("initial production driver startup");
    fs::create_dir_all(execution_bridge_record_path(records_dir.as_path(), 1))
        .expect("block record publication with directory");
    driver
        .on_commit(NodeExecutionCommitContext {
            world_id: "w1".to_string(),
            node_id: "node-a".to_string(),
            proposer_id: "node-a".to_string(),
            height: 1,
            slot: 0,
            epoch: 0,
            node_block_hash: "node-h1".to_string(),
            action_root: compute_consensus_action_root(&[]).expect("empty action root"),
            committed_actions: Vec::new(),
            committed_at_unix_ms: 1_000,
        })
        .expect_err("record publication failure must abort commit");
    assert!(records_dir.join("retention-in-progress").exists());
    drop(driver);
    fs::remove_dir_all(execution_bridge_record_path(records_dir.as_path(), 1))
        .expect("remove record publication blocker");

    let driver = NodeRuntimeExecutionDriver::new_with_storage_profile(
        state_path,
        world_dir,
        records_dir.clone(),
        storage_root,
        &profile,
    )
    .expect("restart production driver");

    assert!(driver.retention_reconcile_pending);
    assert!(records_dir.join("retention-degraded").exists());
    assert!(!records_dir.join("retention-in-progress").exists());

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn execution_bridge_pin_set_keeps_latest_head_and_hot_window_refs() {
    let dir = temp_dir("execution-bridge-pin-set-hot-window");
    let records_dir = dir.join("records");
    let store = LocalCasStore::new(dir.join("store"));
    fs::create_dir_all(records_dir.as_path()).expect("create records dir");

    let mut all_refs = Vec::new();
    let mut records = Vec::new();
    for height in 1..=4 {
        let record =
            persist_test_execution_record_with_store_refs(records_dir.as_path(), &store, height);
        all_refs.extend(record.snapshot_ref.iter().cloned());
        all_refs.extend(record.journal_ref.iter().cloned());
        all_refs.extend(record.latest_state_ref.iter().cloned());
        all_refs.extend(record.external_effect_ref.iter().cloned());
        if let Some(simulator_mirror) = record.simulator_mirror.as_ref() {
            all_refs.push(simulator_mirror.snapshot_ref.clone());
            all_refs.push(simulator_mirror.journal_ref.clone());
        }
        records.push(record);
    }
    all_refs.sort();
    all_refs.dedup();

    for content_ref in &all_refs {
        store.pin(content_ref.as_str()).expect("pre-pin record ref");
    }

    let pin_set =
        sync_execution_bridge_pin_set(records_dir.as_path(), &store, 2).expect("sync pin set");
    assert_eq!(pin_set.latest_height, Some(4));
    assert_eq!(pin_set.hot_window_start_height, Some(3));

    let actual_pins = store
        .list_effective_pins()
        .expect("list pins")
        .into_iter()
        .collect::<BTreeSet<_>>();
    assert!(
        store.list_pins().expect("list legacy pins").is_empty(),
        "full reconciliation left permanent legacy over-pins"
    );
    let mut expected_pins = BTreeSet::new();
    for record in &records {
        expected_pins.extend(record.external_effect_ref.iter().cloned());
        if record.height >= 3 {
            expected_pins.extend(record.snapshot_ref.iter().cloned());
            expected_pins.extend(record.journal_ref.iter().cloned());
            if let Some(simulator_mirror) = record.simulator_mirror.as_ref() {
                expected_pins.insert(simulator_mirror.snapshot_ref.clone());
                expected_pins.insert(simulator_mirror.journal_ref.clone());
            }
        }
        if record.height == 4 {
            expected_pins.extend(record.latest_state_ref.iter().cloned());
        }
    }
    assert_eq!(actual_pins, expected_pins);
    assert!(
        !records[0]
            .snapshot_ref
            .as_ref()
            .is_some_and(|snapshot_ref| actual_pins.contains(snapshot_ref))
    );
    assert!(
        !records[1]
            .journal_ref
            .as_ref()
            .is_some_and(|journal_ref| actual_pins.contains(journal_ref))
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn execution_bridge_pin_set_keeps_checkpoint_refs_outside_hot_window() {
    let dir = temp_dir("execution-bridge-pin-set-checkpoint");
    let records_dir = dir.join("records");
    let store = LocalCasStore::new(dir.join("store"));
    fs::create_dir_all(records_dir.as_path()).expect("create records dir");

    for height in 1..=3 {
        let _ =
            persist_test_execution_record_with_store_refs(records_dir.as_path(), &store, height);
    }

    let checkpoint_latest_state_ref = store
        .put_bytes(b"checkpoint-latest-state")
        .expect("store checkpoint latest state");
    let checkpoint_snapshot_ref = store
        .put_bytes(b"checkpoint-snapshot")
        .expect("store checkpoint snapshot");
    let checkpoint_journal_ref = store
        .put_bytes(b"checkpoint-journal")
        .expect("store checkpoint journal");
    let checkpoint = ExecutionCheckpointManifest::new(
        "w1".to_string(),
        1,
        "exec-h1".to_string(),
        "state-root-1".to_string(),
        checkpoint_latest_state_ref.clone(),
        Some(checkpoint_snapshot_ref.clone()),
        Some(checkpoint_journal_ref.clone()),
        1_000,
    )
    .expect("checkpoint");
    persist_execution_checkpoint_manifest(records_dir.as_path(), &checkpoint)
        .expect("persist checkpoint");

    let pin_set =
        sync_execution_bridge_pin_set(records_dir.as_path(), &store, 1).expect("sync pin set");
    let actual_pins = pin_set.pinned_refs;
    assert!(actual_pins.contains(&checkpoint_latest_state_ref));
    assert!(actual_pins.contains(&checkpoint_snapshot_ref));
    assert!(actual_pins.contains(&checkpoint_journal_ref));

    let _ = fs::remove_dir_all(dir);
}
