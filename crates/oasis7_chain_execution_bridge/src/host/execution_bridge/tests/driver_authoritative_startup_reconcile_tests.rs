#![cfg_attr(not(feature = "test_tier_full"), allow(dead_code, unused_imports))]
use super::*;

#[cfg(feature = "test_tier_full")]
#[test]
fn node_runtime_execution_driver_startup_restores_lower_authoritative_head_when_state_head_lacks_exact_record()
 {
    let dir = temp_dir("execution-driver-startup-stale-state-head");
    let state_path = dir.join("state.json");
    let world_dir = dir.join("world");
    let records_dir = dir.join("records");
    let storage_root = dir.join("store");
    let mut driver = NodeRuntimeExecutionDriver::new(
        state_path.clone(),
        world_dir.clone(),
        records_dir.clone(),
        storage_root.clone(),
    )
    .expect("driver");
    let action_root = compute_consensus_action_root(&[]).expect("empty action root");
    let authoritative_height_one = driver
        .on_commit(NodeExecutionCommitContext {
            world_id: "w1".to_string(),
            node_id: "node-a".to_string(),
            proposer_id: "node-a".to_string(),
            height: 1,
            slot: 0,
            epoch: 0,
            node_block_hash: "node-h1".to_string(),
            action_root,
            committed_actions: Vec::new(),
            committed_at_unix_ms: 1_000,
        })
        .expect("seed authoritative record");
    drop(driver);

    let authoritative_latest =
        load_execution_bridge_record(records_dir.join("latest.json").as_path())
            .expect("load latest authoritative record");
    assert_eq!(authoritative_latest.height, 1);
    assert_eq!(
        authoritative_latest.execution_block_hash.as_str(),
        authoritative_height_one.execution_block_hash.as_str()
    );
    assert_eq!(
        authoritative_latest.execution_state_root.as_str(),
        authoritative_height_one.execution_state_root.as_str()
    );

    persist_execution_bridge_state(
        state_path.as_path(),
        &ExecutionBridgeState {
            last_applied_committed_height: 2,
            last_execution_block_hash: Some("stale-execution-hash".to_string()),
            last_execution_state_root: Some("stale-state-root".to_string()),
            last_node_block_hash: Some("stale-node-hash".to_string()),
        },
    )
    .expect("persist stale state head");

    let restarted =
        NodeRuntimeExecutionDriver::new(state_path.clone(), world_dir, records_dir, storage_root)
            .expect("startup restores the lower authoritative head");
    let restored_state =
        load_execution_bridge_state(state_path.as_path()).expect("load restored state");

    assert_eq!(restored_state.last_applied_committed_height, 1);
    assert_eq!(
        restored_state.last_execution_block_hash.as_deref(),
        Some(authoritative_height_one.execution_block_hash.as_str())
    );
    assert_eq!(
        restored_state.last_execution_state_root.as_deref(),
        Some(authoritative_height_one.execution_state_root.as_str())
    );
    assert_eq!(
        restored_state.last_node_block_hash.as_deref(),
        Some("node-h1")
    );
    assert_eq!(restarted.state.last_applied_committed_height, 1);
    let _ = fs::remove_dir_all(dir);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn node_runtime_execution_driver_startup_uses_higher_durable_record_when_latest_pointer_is_stale() {
    let dir = temp_dir("execution-driver-startup-stale-latest-pointer");
    let state_path = dir.join("state.json");
    let world_dir = dir.join("world");
    let records_dir = dir.join("records");
    let storage_root = dir.join("store");
    let mut driver = NodeRuntimeExecutionDriver::new(
        state_path.clone(),
        world_dir.clone(),
        records_dir.clone(),
        storage_root.clone(),
    )
    .expect("driver");
    let action_root = compute_consensus_action_root(&[]).expect("empty action root");
    driver
        .on_commit(NodeExecutionCommitContext {
            world_id: "w1".to_string(),
            node_id: "node-a".to_string(),
            proposer_id: "node-a".to_string(),
            height: 1,
            slot: 0,
            epoch: 0,
            node_block_hash: "node-h1".to_string(),
            action_root: action_root.clone(),
            committed_actions: Vec::new(),
            committed_at_unix_ms: 1_000,
        })
        .expect("commit height one");
    let height_two = driver
        .on_commit(NodeExecutionCommitContext {
            world_id: "w1".to_string(),
            node_id: "node-a".to_string(),
            proposer_id: "node-a".to_string(),
            height: 2,
            slot: 1,
            epoch: 0,
            node_block_hash: "node-h2".to_string(),
            action_root,
            committed_actions: Vec::new(),
            committed_at_unix_ms: 2_000,
        })
        .expect("commit height two");
    drop(driver);

    let height_two_path = execution_bridge_record_path(records_dir.as_path(), 2);
    let height_two_bytes = fs::read(height_two_path.as_path()).expect("read durable height two");
    let stale_latest = fs::read(execution_bridge_record_path(records_dir.as_path(), 1))
        .expect("read durable height one");
    fs::write(records_dir.join("latest.json"), stale_latest).expect("install stale latest pointer");
    fs::remove_file(state_path.as_path()).expect("remove bridge state cache");

    let restarted = NodeRuntimeExecutionDriver::new(
        state_path.clone(),
        world_dir,
        records_dir.clone(),
        storage_root,
    )
    .expect("startup must recover the highest valid durable record");
    assert_eq!(restarted.state.last_applied_committed_height, 2);
    assert_eq!(
        restarted.state.last_execution_block_hash.as_deref(),
        Some(height_two.execution_block_hash.as_str())
    );
    assert_eq!(
        restarted.state.last_execution_state_root.as_deref(),
        Some(height_two.execution_state_root.as_str())
    );
    assert_eq!(
        restarted.state.last_node_block_hash.as_deref(),
        Some("node-h2")
    );
    assert_eq!(
        fs::read(height_two_path).expect("read height two after startup"),
        height_two_bytes
    );
    let _ = fs::remove_dir_all(dir);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn node_runtime_execution_driver_startup_rejects_lower_v3_record_missing_journal_ref() {
    let dir = temp_dir("execution-driver-startup-malformed-lower-v3-record");
    let state_path = dir.join("state.json");
    let world_dir = dir.join("world");
    let records_dir = dir.join("records");
    let storage_root = dir.join("store");
    let mut driver = NodeRuntimeExecutionDriver::new(
        state_path.clone(),
        world_dir.clone(),
        records_dir.clone(),
        storage_root.clone(),
    )
    .expect("driver");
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
        .expect("seed authoritative record");
    drop(driver);

    let record_path = execution_bridge_record_path(records_dir.as_path(), 1);
    let mut malformed_record =
        load_execution_bridge_record(record_path.as_path()).expect("load authoritative record");
    assert_eq!(
        malformed_record.schema_version,
        EXECUTION_BRIDGE_RECORD_SCHEMA_V3
    );
    malformed_record.journal_ref = None;
    let malformed_bytes = serde_json::to_vec_pretty(&malformed_record)
        .expect("serialize malformed authoritative record");
    fs::write(record_path, malformed_bytes.as_slice()).expect("write malformed height record");
    fs::write(records_dir.join("latest.json"), malformed_bytes)
        .expect("write malformed latest record");
    persist_execution_bridge_state(
        state_path.as_path(),
        &ExecutionBridgeState {
            last_applied_committed_height: 2,
            last_execution_block_hash: Some("stale-execution-hash".to_string()),
            last_execution_state_root: Some("stale-state-root".to_string()),
            last_node_block_hash: Some("stale-node-hash".to_string()),
        },
    )
    .expect("persist ahead state head");

    let err =
        match NodeRuntimeExecutionDriver::new(state_path, world_dir, records_dir, storage_root) {
            Ok(_) => panic!("startup must reject malformed lower V3 authority"),
            Err(err) => err,
        };
    assert!(
        err.contains("authoritative v3 record missing exact CAS refs"),
        "unexpected startup error: {err}"
    );
    let _ = fs::remove_dir_all(dir);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn node_runtime_execution_driver_reconciles_stale_state_from_exact_record() {
    let dir = temp_dir("execution-driver-stale-state-reconcile");
    let state_path = dir.join("state.json");
    let world_dir = dir.join("world");
    let records_dir = dir.join("records");
    let storage_root = dir.join("store");
    let mut driver = NodeRuntimeExecutionDriver::new(
        state_path.clone(),
        world_dir.clone(),
        records_dir.clone(),
        storage_root.clone(),
    )
    .expect("driver");
    let empty_action_root = compute_consensus_action_root(&[]).expect("empty action root");
    let mut last_result = None;
    for height in 1..=3 {
        last_result = Some(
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
                .expect("seed commit"),
        );
    }
    let height_three = last_result.expect("height three result");
    drop(driver);

    let stale_state = ExecutionBridgeState {
        last_applied_committed_height: 4,
        last_execution_block_hash: Some("stale-execution-hash".to_string()),
        last_execution_state_root: Some("stale-state-root".to_string()),
        last_node_block_hash: Some("stale-node-hash".to_string()),
    };
    persist_execution_bridge_state(state_path.as_path(), &stale_state)
        .expect("persist stale state");
    let mut restarted = NodeRuntimeExecutionDriver::new(
        state_path.clone(),
        world_dir.clone(),
        records_dir.clone(),
        storage_root,
    )
    .expect("restarted driver");
    let reconciled = restarted
        .on_commit(NodeExecutionCommitContext {
            world_id: "w1".to_string(),
            node_id: "node-a".to_string(),
            proposer_id: "node-a".to_string(),
            height: 3,
            slot: 2,
            epoch: 0,
            node_block_hash: "node-h3".to_string(),
            action_root: empty_action_root,
            committed_actions: Vec::new(),
            committed_at_unix_ms: 3_000,
        })
        .expect("reconcile stale state from record");

    assert_eq!(reconciled.execution_height, 3);
    assert_eq!(
        reconciled.execution_block_hash,
        height_three.execution_block_hash
    );
    assert_eq!(
        reconciled.execution_state_root,
        height_three.execution_state_root
    );

    let state = load_execution_bridge_state(state_path.as_path()).expect("load reconciled state");
    assert_eq!(state.last_applied_committed_height, 3);
    assert_eq!(
        state.last_execution_block_hash.as_deref(),
        Some(height_three.execution_block_hash.as_str())
    );
    assert_eq!(
        state.last_execution_state_root.as_deref(),
        Some(height_three.execution_state_root.as_str())
    );
    assert_eq!(state.last_node_block_hash.as_deref(), Some("node-h3"));
    let _ = fs::remove_dir_all(dir);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn node_runtime_execution_driver_restart_reconciles_newer_published_record_when_state_is_stale() {
    let dir = temp_dir("execution-driver-restart-newer-published-record");
    let state_path = dir.join("state.json");
    let world_dir = dir.join("world");
    let records_dir = dir.join("records");
    let storage_root = dir.join("store");
    let mut driver = NodeRuntimeExecutionDriver::new(
        state_path.clone(),
        world_dir.clone(),
        records_dir.clone(),
        storage_root.clone(),
    )
    .expect("driver");
    let action_root = compute_consensus_action_root(&[]).expect("empty action root");
    let first = driver
        .on_commit(NodeExecutionCommitContext {
            world_id: "w1".to_string(),
            node_id: "node-a".to_string(),
            proposer_id: "node-a".to_string(),
            height: 1,
            slot: 0,
            epoch: 0,
            node_block_hash: "node-h1".to_string(),
            action_root: action_root.clone(),
            committed_actions: Vec::new(),
            committed_at_unix_ms: 1_000,
        })
        .expect("commit height one");
    let second = driver
        .on_commit(NodeExecutionCommitContext {
            world_id: "w1".to_string(),
            node_id: "node-a".to_string(),
            proposer_id: "node-a".to_string(),
            height: 2,
            slot: 1,
            epoch: 0,
            node_block_hash: "node-h2".to_string(),
            action_root: action_root.clone(),
            committed_actions: Vec::new(),
            committed_at_unix_ms: 2_000,
        })
        .expect("commit height two");
    drop(driver);

    persist_execution_bridge_state(
        state_path.as_path(),
        &ExecutionBridgeState {
            last_applied_committed_height: 1,
            last_execution_block_hash: Some(first.execution_block_hash.clone()),
            last_execution_state_root: Some(first.execution_state_root.clone()),
            last_node_block_hash: Some("node-h1".to_string()),
        },
    )
    .expect("simulate crash after height-two record publication");

    let mut restarted =
        NodeRuntimeExecutionDriver::new(state_path.clone(), world_dir, records_dir, storage_root)
            .expect("restart reconciles newer authoritative record");
    assert_eq!(restarted.state.last_applied_committed_height, 2);
    let replayed = restarted
        .on_commit(NodeExecutionCommitContext {
            world_id: "w1".to_string(),
            node_id: "node-a".to_string(),
            proposer_id: "node-a".to_string(),
            height: 2,
            slot: 1,
            epoch: 0,
            node_block_hash: "node-h2".to_string(),
            action_root,
            committed_actions: Vec::new(),
            committed_at_unix_ms: 2_000,
        })
        .expect("equal-height delivery is idempotent after restart");
    assert_eq!(replayed.execution_block_hash, second.execution_block_hash);
    assert_eq!(replayed.execution_state_root, second.execution_state_root);
    let _ = fs::remove_dir_all(dir);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn node_runtime_execution_driver_recovers_malformed_v2_record_from_state_root_and_local_journal() {
    let dir = temp_dir("execution-driver-malformed-v2-recovery");
    let state_path = dir.join("state.json");
    let world_dir = dir.join("world");
    let records_dir = dir.join("records");
    let storage_root = dir.join("store");
    let mut driver = NodeRuntimeExecutionDriver::new(
        state_path.clone(),
        world_dir.clone(),
        records_dir.clone(),
        storage_root.clone(),
    )
    .expect("driver");
    let empty_action_root = compute_consensus_action_root(&[]).expect("empty action root");
    let mut commit_results = Vec::new();
    for height in 1..=3 {
        let result = driver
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
            .expect("seed commit");
        commit_results.push(result);
    }
    drop(driver);

    let record_path = execution_bridge_record_path(records_dir.as_path(), 1);
    let record_bytes = fs::read(record_path.as_path()).expect("read original record");
    let mut record_json: serde_json::Value =
        serde_json::from_slice(record_bytes.as_slice()).expect("parse original record");
    record_json["schema_version"] = serde_json::json!(EXECUTION_BRIDGE_RECORD_SCHEMA_V2);
    record_json
        .as_object_mut()
        .expect("record json object")
        .remove("latest_state_ref");
    record_json
        .as_object_mut()
        .expect("record json object")
        .remove("snapshot_ref");
    record_json
        .as_object_mut()
        .expect("record json object")
        .remove("journal_ref");
    let malformed_bytes =
        serde_json::to_vec_pretty(&record_json).expect("serialize malformed record");
    crate::write_bytes_atomic(record_path.as_path(), malformed_bytes.as_slice())
        .expect("persist malformed record");

    let stale_state = ExecutionBridgeState {
        last_applied_committed_height: 4,
        last_execution_block_hash: Some("stale-execution-hash".to_string()),
        last_execution_state_root: Some("stale-state-root".to_string()),
        last_node_block_hash: Some("stale-node-hash".to_string()),
    };
    persist_execution_bridge_state(state_path.as_path(), &stale_state)
        .expect("persist stale state");
    fs::write(
        records_dir.join("retention-degraded"),
        b"interrupted incremental retention\n",
    )
    .expect("persist interrupted retention marker");

    let mut restarted = NodeRuntimeExecutionDriver::new(
        state_path.clone(),
        world_dir,
        records_dir.clone(),
        storage_root,
    )
    .expect("restarted driver");
    let recovered_height_one = restarted
        .on_commit(NodeExecutionCommitContext {
            world_id: "w1".to_string(),
            node_id: "node-a".to_string(),
            proposer_id: "node-a".to_string(),
            height: 1,
            slot: 0,
            epoch: 0,
            node_block_hash: "node-h1".to_string(),
            action_root: empty_action_root.clone(),
            committed_actions: Vec::new(),
            committed_at_unix_ms: 1_000,
        })
        .expect("recover malformed height-1 record");
    assert_eq!(recovered_height_one.execution_height, 1);
    assert_eq!(
        recovered_height_one.execution_block_hash,
        commit_results[0].execution_block_hash
    );
    assert_eq!(
        recovered_height_one.execution_state_root,
        commit_results[0].execution_state_root
    );
    assert!(
        records_dir.join("retention-degraded").exists(),
        "stale-height recovery must precede destructive full reconciliation"
    );

    let continued_height_two = restarted
        .on_commit(NodeExecutionCommitContext {
            world_id: "w1".to_string(),
            node_id: "node-a".to_string(),
            proposer_id: "node-a".to_string(),
            height: 2,
            slot: 1,
            epoch: 0,
            node_block_hash: "node-h2".to_string(),
            action_root: empty_action_root,
            committed_actions: Vec::new(),
            committed_at_unix_ms: 2_000,
        })
        .expect("continue after malformed-record recovery");
    assert_eq!(continued_height_two.execution_height, 2);
    assert_eq!(
        continued_height_two.execution_block_hash,
        commit_results[1].execution_block_hash
    );
    assert_eq!(
        continued_height_two.execution_state_root,
        commit_results[1].execution_state_root
    );

    let repaired_record =
        load_execution_bridge_record(record_path.as_path()).expect("load repaired height-1 record");
    assert_eq!(
        repaired_record.latest_state_ref.as_deref(),
        Some(repaired_record.execution_state_root.as_str())
    );
    assert_eq!(
        repaired_record.snapshot_ref.as_deref(),
        Some(repaired_record.execution_state_root.as_str())
    );
    assert!(
        repaired_record
            .journal_ref
            .as_deref()
            .is_some_and(|journal_ref| !journal_ref.is_empty())
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn node_runtime_execution_driver_rejects_stale_restore_from_other_world() {
    let dir = temp_dir("execution-driver-stale-state-world-mismatch");
    let state_path = dir.join("state.json");
    let world_dir = dir.join("world");
    let records_dir = dir.join("records");
    let storage_root = dir.join("store");
    let mut driver = NodeRuntimeExecutionDriver::new(
        state_path.clone(),
        world_dir.clone(),
        records_dir.clone(),
        storage_root.clone(),
    )
    .expect("driver");
    let empty_action_root = compute_consensus_action_root(&[]).expect("empty action root");

    driver
        .on_commit(NodeExecutionCommitContext {
            world_id: "w1".to_string(),
            node_id: "node-a".to_string(),
            proposer_id: "node-a".to_string(),
            height: 1,
            slot: 0,
            epoch: 0,
            node_block_hash: "node-h1".to_string(),
            action_root: empty_action_root.clone(),
            committed_actions: Vec::new(),
            committed_at_unix_ms: 1_000,
        })
        .expect("seed commit");
    drop(driver);

    let stale_state = ExecutionBridgeState {
        last_applied_committed_height: 2,
        last_execution_block_hash: Some("stale-execution-hash".to_string()),
        last_execution_state_root: Some("stale-state-root".to_string()),
        last_node_block_hash: Some("stale-node-hash".to_string()),
    };
    persist_execution_bridge_state(state_path.as_path(), &stale_state)
        .expect("persist stale state");

    let mut restarted =
        NodeRuntimeExecutionDriver::new(state_path, world_dir, records_dir, storage_root)
            .expect("restarted driver");
    let err = restarted
        .on_commit(NodeExecutionCommitContext {
            world_id: "w2".to_string(),
            node_id: "node-a".to_string(),
            proposer_id: "node-a".to_string(),
            height: 1,
            slot: 0,
            epoch: 0,
            node_block_hash: "node-h1".to_string(),
            action_root: empty_action_root,
            committed_actions: Vec::new(),
            committed_at_unix_ms: 1_000,
        })
        .expect_err("world mismatch should fail closed");
    assert!(
        err.contains("stale-height restore world_id mismatch"),
        "unexpected mismatch error: {err}"
    );
    let _ = fs::remove_dir_all(dir);
}
