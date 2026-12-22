use super::*;

#[test]
fn commit_cold_index_uses_canonical_layout_and_refreshes_hot_range() {
    let dir = temp_dir("commit-cold-index-layout");
    let world_id = "world-commit-cold-index-layout";
    let config = NodeReplicationConfig::new(&dir)
        .expect("config")
        .with_max_hot_commit_messages(2)
        .expect("hot commit cap");
    let runtime = ReplicationRuntime::new(&config, "node-a").expect("runtime");

    runtime
        .persist_commit_message(1, &signed_remote_message(81, world_id, "node-b", 1))
        .expect("persist message 1");
    runtime
        .persist_commit_message(100, &signed_remote_message(82, world_id, "node-b", 100))
        .expect("persist message 100");
    runtime
        .persist_commit_message(101, &signed_remote_message(83, world_id, "node-b", 101))
        .expect("persist message 101");

    let canonical_path = dir
        .join(storage_cold_index_dir_name(COMMIT_MESSAGE_DIR))
        .join(STORAGE_COLD_INDEX_MANIFEST_FILE);
    assert!(
        canonical_path.exists(),
        "canonical cold index manifest should exist"
    );
    assert!(
        dir.join("replication_commit_messages_cold_index.json")
            .exists(),
        "legacy cold index alias should remain available during protocol rollout"
    );

    let cold_index = load_commit_message_cold_index_from_root(dir.as_path()).expect("cold index");
    assert_eq!(cold_index.manifest.namespace, COMMIT_MESSAGE_DIR);
    assert_eq!(cold_index.manifest.key_kind, "height");
    assert_eq!(
        cold_index.manifest.value_kind,
        STORAGE_COLD_INDEX_VALUE_KIND_COMMIT_PACK_REF
    );
    assert_eq!(
        cold_index.manifest.hot_range,
        Some(oasis7_proto::storage_cold_index::StorageColdIndexRange {
            from_key: 100,
            to_key: 101,
        })
    );
    assert_eq!(
        cold_index.manifest.cold_range_anchor,
        Some(
            oasis7_proto::storage_cold_index::StorageColdIndexRangeAnchor {
                from_key: 1,
                to_key: 1,
                first_content_hash: cold_entry_content_hash(&cold_index, 1),
                last_content_hash: cold_entry_content_hash(&cold_index, 1),
                entry_count: 1,
            }
        )
    );

    let canonical_bytes = std::fs::read(&canonical_path).expect("read canonical cold index");
    assert!(
        !canonical_bytes.contains(&b'\n'),
        "cold index manifest should be written without pretty-print newlines"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn commit_cold_index_packs_multiple_heights_into_shared_segment_file() {
    let dir = temp_dir("commit-cold-pack-shared-segment");
    let world_id = "world-commit-cold-pack-shared-segment";
    let config = NodeReplicationConfig::new(&dir)
        .expect("config")
        .with_max_hot_commit_messages(2)
        .expect("hot commit cap");
    let runtime = ReplicationRuntime::new(&config, "node-a").expect("runtime");

    for height in 1..=4 {
        runtime
            .persist_commit_message(
                height,
                &signed_remote_message(120 + height as u8, world_id, "node-b", height),
            )
            .expect("persist packed commit message");
    }

    let cold_index = load_commit_message_cold_index_from_root(dir.as_path()).expect("cold index");
    let entry_1 = cold_index.by_height.get(&1).expect("height 1");
    let entry_2 = cold_index.by_height.get(&2).expect("height 2");
    match (entry_1, entry_2) {
        (
            commit_retention::CommitMessageColdEntry::PackRef(pack_1),
            commit_retention::CommitMessageColdEntry::PackRef(pack_2),
        ) => {
            assert_eq!(
                pack_1.segment_id, pack_2.segment_id,
                "nearby cold heights should share one pack segment"
            );
            assert!(
                pack_2.offset > pack_1.offset,
                "later packed commit should append after earlier one"
            );
            let segment_path = dir
                .join(storage_cold_index_dir_name(COMMIT_MESSAGE_DIR))
                .join("segments")
                .join(format!("{}.pack", pack_1.segment_id));
            assert!(segment_path.exists(), "pack segment should exist");
        }
        _ => panic!("cold entries should be rewritten as pack refs"),
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prune_hot_commit_messages_sweeps_existing_orphan_blobs_after_offload() {
    let dir = temp_dir("commit-prune-orphan-sweep");
    let world_id = "world-commit-prune-orphan-sweep";
    let config = NodeReplicationConfig::new(&dir)
        .expect("config")
        .with_max_hot_commit_messages(2)
        .expect("hot commit cap");
    let runtime = ReplicationRuntime::new(&config, "node-a").expect("runtime");

    let message_1 = signed_remote_message(71, world_id, "node-b", 1);
    let message_2 = signed_remote_message(72, world_id, "node-b", 2);
    runtime
        .persist_commit_message(1, &message_1)
        .expect("persist message 1");
    runtime
        .persist_commit_message(2, &message_2)
        .expect("persist message 2");

    let legacy_bytes = serde_json::to_vec_pretty(&message_1).expect("legacy pretty payload");
    let legacy_hash = runtime
        .store
        .put_bytes(legacy_bytes.as_slice())
        .expect("store orphan payload");
    let legacy_blob_path = dir
        .join("store")
        .join("blobs")
        .join(format!("{legacy_hash}.blob"));
    assert!(
        legacy_blob_path.exists(),
        "legacy orphan blob should exist before sweep"
    );

    runtime
        .persist_commit_message(3, &signed_remote_message(73, world_id, "node-b", 3))
        .expect("persist message 3");

    assert!(
        !legacy_blob_path.exists(),
        "hot-window offload should opportunistically prune legacy orphan blobs"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prune_hot_commit_messages_keeps_pinned_execution_checkpoint_blobs() {
    let dir = temp_dir("commit-prune-checkpoint-pins");
    let world_id = "world-commit-prune-checkpoint-pins";
    let config = NodeReplicationConfig::new(&dir)
        .expect("config")
        .with_max_hot_commit_messages(1)
        .expect("hot commit cap");
    let mut runtime = ReplicationRuntime::new(&config, "node-a").expect("runtime");
    let checkpoint = NodeExecutionCheckpointBundle {
        height: 1,
        execution_block_hash: "exec-block-1".to_string(),
        execution_state_root: "exec-state-1".to_string(),
        manifest_json: br#"{"checkpoint":1}"#.to_vec(),
        blobs: vec![NodeExecutionCheckpointBlob {
            content_hash: oasis7_cas::blake3_hex(b"checkpoint-snapshot"),
            bytes: b"checkpoint-snapshot".to_vec(),
        }],
    };
    let actions = vec![
        NodeConsensusAction::from_payload(1, "player-a", vec![1]).unwrap(),
        NodeConsensusAction::from_payload(2, "player-b", vec![2]).unwrap(),
    ];
    let decision_1 = PosDecision {
        height: 1,
        slot: 1,
        epoch: 0,
        proposer_id: "node-a".to_string(),
        status: PosConsensusStatus::Committed,
        block_hash: "block-1".to_string(),
        action_root: crate::compute_consensus_action_root(&actions).unwrap(),
        committed_actions: actions,
        approved_stake: 100,
        rejected_stake: 0,
        required_stake: 67,
        total_stake: 100,
    };
    let original_actions = decision_1.committed_actions.as_ptr();
    let descriptor = runtime
        .build_local_commit_message_with_checkpoint(
            "node-a",
            world_id,
            1_000,
            &decision_1,
            Some("exec-block-1"),
            Some("exec-state-1"),
            Some(checkpoint),
        )
        .expect("build checkpoint commit")
        .expect("message")
        .payload;
    let decoded = serde_json::from_slice::<ReplicatedCommitPayload>(&descriptor).expect("payload");
    assert_eq!(decoded.actions, decision_1.committed_actions);
    assert_eq!(decoded.action_root, decision_1.action_root);
    assert_eq!(serde_json::to_vec(&decoded).unwrap(), descriptor);
    assert_eq!(decision_1.committed_actions.as_ptr(), original_actions);
    let descriptor = decoded.execution_checkpoint.expect("checkpoint descriptor");

    let decision_2 = PosDecision {
        height: 2,
        slot: 2,
        epoch: 0,
        proposer_id: "node-a".to_string(),
        status: PosConsensusStatus::Committed,
        block_hash: "block-2".to_string(),
        action_root: empty_action_root(),
        committed_actions: Vec::new(),
        approved_stake: 100,
        rejected_stake: 0,
        required_stake: 67,
        total_stake: 100,
    };
    runtime
        .build_local_commit_message_with_checkpoint(
            "node-a",
            world_id,
            2_000,
            &decision_2,
            Some("exec-block-2"),
            Some("exec-state-2"),
            None,
        )
        .expect("build second commit")
        .expect("message");

    assert!(
        runtime
            .load_execution_checkpoint_bundle(&descriptor)
            .expect("load checkpoint bundle after prune")
            .is_some()
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn load_commit_message_by_height_migrates_legacy_only_cold_index_to_canonical_layout() {
    let dir = temp_dir("commit-cold-index-legacy-only");
    let world_id = "world-commit-cold-index-legacy-only";
    let config = NodeReplicationConfig::new(&dir)
        .expect("config")
        .with_max_hot_commit_messages(2)
        .expect("hot commit cap");
    let runtime = ReplicationRuntime::new(&config, "node-a").expect("runtime");

    let message_1 = signed_remote_message(91, world_id, "node-b", 1);
    let message_2 = signed_remote_message(92, world_id, "node-b", 2);
    let message_1_bytes = serde_json::to_vec(&message_1).expect("serialize message 1");
    let message_2_bytes = serde_json::to_vec(&message_2).expect("serialize message 2");
    let hash_1 = runtime
        .store
        .put_bytes(message_1_bytes.as_slice())
        .expect("store legacy message 1");
    let hash_2 = runtime
        .store
        .put_bytes(message_2_bytes.as_slice())
        .expect("store legacy message 2");
    let legacy_blob_1 = runtime.store.blobs_dir().join(format!("{hash_1}.blob"));
    let legacy_blob_2 = runtime.store.blobs_dir().join(format!("{hash_2}.blob"));
    assert!(legacy_blob_1.exists(), "legacy blob 1 should exist");
    assert!(legacy_blob_2.exists(), "legacy blob 2 should exist");

    let legacy_index_path = dir.join("replication_commit_messages_cold_index.json");
    std::fs::write(
        &legacy_index_path,
        serde_json::to_vec(&serde_json::json!({
            "schema_version": 1,
            "namespace": COMMIT_MESSAGE_DIR,
            "key_kind": "height",
            "value_kind": "content_hash",
            "by_height": {
                "1": hash_1,
                "2": hash_2,
            }
        }))
        .expect("serialize legacy cold index"),
    )
    .expect("write legacy cold index");
    let canonical_dir = dir.join(storage_cold_index_dir_name(COMMIT_MESSAGE_DIR));
    assert!(
        !canonical_dir.exists(),
        "canonical cold index dir should not exist before migration"
    );

    let loaded_1 = runtime
        .load_commit_message_by_height(world_id, 1)
        .expect("load commit height 1")
        .expect("cold commit height 1 should exist");
    assert_eq!(loaded_1.record.content_hash, message_1.record.content_hash);
    assert!(
        canonical_dir
            .join(STORAGE_COLD_INDEX_MANIFEST_FILE)
            .exists(),
        "legacy-only cold index should backfill canonical manifest on read"
    );
    let cold_index = load_commit_message_cold_index_from_root(dir.as_path()).expect("cold index");
    assert_eq!(
        cold_index.manifest.value_kind,
        STORAGE_COLD_INDEX_VALUE_KIND_COMMIT_PACK_REF
    );
    assert!(
        matches!(
            cold_index.by_height.get(&1),
            Some(commit_retention::CommitMessageColdEntry::PackRef(_))
        ),
        "legacy hash entry should migrate into pack ref"
    );
    assert!(
        !legacy_blob_1.exists() && !legacy_blob_2.exists(),
        "migrated legacy CAS blobs should be deleted once pack refs are persisted"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn load_commit_message_cold_index_restores_compat_alias_from_canonical_manifest() {
    let dir = temp_dir("commit-cold-index-restore-compat");
    let world_id = "world-commit-cold-index-restore-compat";
    let config = NodeReplicationConfig::new(&dir)
        .expect("config")
        .with_max_hot_commit_messages(2)
        .expect("hot commit cap");
    let runtime = ReplicationRuntime::new(&config, "node-a").expect("runtime");

    runtime
        .persist_commit_message(1, &signed_remote_message(94, world_id, "node-b", 1))
        .expect("persist message 1");
    runtime
        .persist_commit_message(100, &signed_remote_message(95, world_id, "node-b", 100))
        .expect("persist message 100");

    let compat_alias_path = dir.join("replication_commit_messages_cold_index.json");
    std::fs::remove_file(&compat_alias_path).expect("remove compat alias");
    assert!(
        !compat_alias_path.exists(),
        "compat alias should be removed for test"
    );

    let cold_index = load_commit_message_cold_index_from_root(dir.as_path()).expect("cold index");
    assert_eq!(cold_index.manifest.namespace, COMMIT_MESSAGE_DIR);
    assert!(
        compat_alias_path.exists(),
        "canonical load should restore compat alias"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn load_commit_message_cold_index_recovers_truncated_canonical_from_compat_alias() {
    let dir = temp_dir("commit-cold-index-truncated-canonical");
    let world_id = "world-commit-cold-index-truncated-canonical";
    let config = NodeReplicationConfig::new(&dir)
        .expect("config")
        .with_max_hot_commit_messages(2)
        .expect("hot commit cap");
    let runtime = ReplicationRuntime::new(&config, "node-a").expect("runtime");

    runtime
        .persist_commit_message(1, &signed_remote_message(96, world_id, "node-b", 1))
        .expect("persist message 1");
    runtime
        .persist_commit_message(100, &signed_remote_message(97, world_id, "node-b", 100))
        .expect("persist message 100");

    let canonical_path = dir
        .join(storage_cold_index_dir_name(COMMIT_MESSAGE_DIR))
        .join(STORAGE_COLD_INDEX_MANIFEST_FILE);
    let compat_alias_path = dir.join("replication_commit_messages_cold_index.json");
    let alias_before = std::fs::read(&compat_alias_path).expect("read compat alias");
    std::fs::write(&canonical_path, b"{\"by_height\":{\"1\"").expect("truncate canonical");

    let cold_index = load_commit_message_cold_index_from_root(dir.as_path())
        .expect("recover cold index from compat alias");
    assert!(
        cold_index.by_height.contains_key(&1),
        "compat alias should preserve cold height 1"
    );
    assert_eq!(
        std::fs::read(&compat_alias_path).expect("read compat alias after recovery"),
        alias_before,
        "recovery should not rewrite a valid compat alias differently"
    );
    let canonical_after = load_json_or_default::<CommitMessageColdIndex>(&canonical_path)
        .expect("canonical repaired");
    assert_eq!(canonical_after, cold_index);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn load_latest_commit_message_reads_hot_latest_before_corrupt_cold_index() {
    let dir = temp_dir("latest-commit-hot-before-corrupt-cold-index");
    let world_id = "world-latest-commit-hot-before-corrupt-cold-index";
    let config = NodeReplicationConfig::new(&dir)
        .expect("config")
        .with_max_hot_commit_messages(2)
        .expect("hot commit cap");
    let runtime = ReplicationRuntime::new(&config, "node-a").expect("runtime");

    runtime
        .persist_commit_message(1, &signed_remote_message(98, world_id, "node-b", 1))
        .expect("persist message 1");
    runtime
        .persist_commit_message(100, &signed_remote_message(99, world_id, "node-b", 100))
        .expect("persist message 100");

    let canonical_path = dir
        .join(storage_cold_index_dir_name(COMMIT_MESSAGE_DIR))
        .join(STORAGE_COLD_INDEX_MANIFEST_FILE);
    let compat_alias_path = dir.join("replication_commit_messages_cold_index.json");
    std::fs::write(&canonical_path, b"{\"by_height\":{\"1\"").expect("truncate canonical");
    std::fs::remove_file(&compat_alias_path).expect("remove compat alias");

    let latest = load_latest_commit_message_from_root(dir.as_path(), world_id, 2)
        .expect("load hot latest despite corrupt cold index")
        .expect("latest message");
    assert_eq!(latest.record.sequence, 100);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn load_commit_message_by_height_rejects_invalid_or_out_of_bounds_cold_pack_entry() {
    for (label, segment_id, pack_bytes, len, expected) in [
        (
            "commit-cold-pack-invalid-segment-id",
            "../escape",
            None,
            16,
            "invalid commit message pack segment id",
        ),
        (
            "commit-cold-pack-out-of-bounds",
            "00000000000000000001-00000000000000000256",
            Some(8usize),
            32,
            "pack entry out of bounds",
        ),
    ] {
        let dir = temp_dir(label);
        let world_id = format!("world-{label}");
        let config = NodeReplicationConfig::new(&dir).expect("config");
        let runtime = ReplicationRuntime::new(&config, "node-a").expect("runtime");
        let cold_dir = dir.join(storage_cold_index_dir_name(COMMIT_MESSAGE_DIR));
        std::fs::create_dir_all(cold_dir.join("segments")).expect("create cold index dirs");
        if let Some(pack_len) = pack_bytes {
            std::fs::write(
                cold_dir.join("segments").join(format!("{segment_id}.pack")),
                vec![0u8; pack_len],
            )
            .expect("write short pack file");
        }
        std::fs::write(
            cold_dir.join(STORAGE_COLD_INDEX_MANIFEST_FILE),
            serde_json::to_vec(&serde_json::json!({
                "schema_version": 1,
                "namespace": COMMIT_MESSAGE_DIR,
                "key_kind": "height",
                "value_kind": STORAGE_COLD_INDEX_VALUE_KIND_COMMIT_PACK_REF,
                "by_height": {
                    "1": {
                        "segment_id": segment_id,
                        "offset": 0,
                        "len": len,
                        "content_hash": "deadbeef"
                    }
                }
            }))
            .expect("serialize cold index"),
        )
        .expect("write cold index");

        let err = runtime
            .load_commit_message_by_height(&world_id, 1)
            .expect_err("malformed cold pack entry should fail");
        assert!(matches!(err, NodeError::Replication { reason } if reason.contains(expected)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn commit_cold_index_scan_anchor_matches_readback_boundaries() {
    let dir = temp_dir("commit-cold-index-scan-anchor");
    let world_id = "world-commit-cold-index-scan-anchor";
    let config = NodeReplicationConfig::new(&dir)
        .expect("config")
        .with_max_hot_commit_messages(2)
        .expect("hot commit cap");
    let runtime = ReplicationRuntime::new(&config, "node-a").expect("runtime");

    let mut messages = Vec::new();
    for height in 1..=5 {
        let message = signed_remote_message(100 + height as u8, world_id, "node-b", height);
        runtime
            .persist_commit_message(height, &message)
            .expect("persist commit message");
        messages.push(message);
    }

    let cold_index = load_commit_message_cold_index_from_root(dir.as_path()).expect("cold index");
    let anchor = cold_index
        .manifest
        .cold_range_anchor
        .clone()
        .expect("cold range anchor");
    assert_eq!(anchor.from_key, 1);
    assert_eq!(anchor.to_key, 3);
    assert_eq!(anchor.entry_count, 3);

    let first_cold = runtime
        .load_commit_message_by_height(world_id, anchor.from_key)
        .expect("load first cold height")
        .expect("first cold commit exists");
    let last_cold = runtime
        .load_commit_message_by_height(world_id, anchor.to_key)
        .expect("load last cold height")
        .expect("last cold commit exists");
    assert_eq!(
        cold_entry_content_hash(&cold_index, anchor.from_key),
        anchor.first_content_hash
    );
    assert_eq!(
        cold_entry_content_hash(&cold_index, anchor.to_key),
        anchor.last_content_hash
    );
    assert_eq!(
        first_cold.record.content_hash,
        messages[0].record.content_hash
    );
    assert_eq!(
        last_cold.record.content_hash,
        messages[2].record.content_hash
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prune_hot_commit_messages_uses_latest_height_window_range() {
    let dir = temp_dir("commit-hot-window-range");
    let world_id = "world-commit-hot-window-range";
    let config = NodeReplicationConfig::new(&dir)
        .expect("config")
        .with_max_hot_commit_messages(2)
        .expect("hot commit cap");
    let runtime = ReplicationRuntime::new(&config, "node-a").expect("runtime");

    let message_1 = signed_remote_message(71, world_id, "node-b", 1);
    let message_100 = signed_remote_message(72, world_id, "node-b", 100);
    runtime
        .persist_commit_message(1, &message_1)
        .expect("persist message 1");
    runtime
        .persist_commit_message(100, &message_100)
        .expect("persist message 100");

    assert!(
        !config.commit_message_path(1).exists(),
        "sparse height outside latest-based hot window should be offloaded"
    );
    assert!(
        config.commit_message_path(100).exists(),
        "latest height should remain in hot mirror"
    );

    let retention_plan =
        build_commit_message_retention_plan(dir.as_path(), 2).expect("retention plan");
    assert_eq!(retention_plan.hot_window.latest_height, Some(100));
    assert_eq!(retention_plan.hot_window.hot_window_start_height, Some(99));

    let cold_index = load_commit_message_cold_index_from_root(dir.as_path()).expect("cold index");
    assert!(
        cold_index.by_height.contains_key(&1),
        "cold index should retain offloaded sparse height"
    );

    let loaded_1 = runtime
        .load_commit_message_by_height(world_id, 1)
        .expect("load commit height 1")
        .expect("cold commit height 1 should exist");
    assert_eq!(loaded_1.record.content_hash, message_1.record.content_hash);

    let loaded_100 = runtime
        .load_commit_message_by_height(world_id, 100)
        .expect("load commit height 100")
        .expect("hot commit height 100 should exist");
    assert_eq!(
        loaded_100.record.content_hash,
        message_100.record.content_hash
    );

    let _ = std::fs::remove_dir_all(&dir);
}
