use super::*;

fn committed_decision(height: u64) -> PosDecision {
    PosDecision {
        height,
        slot: height,
        epoch: 0,
        proposer_id: "node-a".into(),
        status: PosConsensusStatus::Committed,
        block_hash: format!("block-{height}"),
        action_root: empty_action_root(),
        committed_actions: vec![],
        approved_stake: 100,
        rejected_stake: 0,
        required_stake: 67,
        total_stake: 100,
    }
}
fn fixture() -> (PathBuf, NodeReplicationConfig, GossipReplicationMessage) {
    fixture_with_proposer("node-a")
}
fn fixture_with_proposer(
    proposer: &str,
) -> (PathBuf, NodeReplicationConfig, GossipReplicationMessage) {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let unique = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = temp_dir(&format!("local-commit-recovery-{unique}"));
    let (private, public) = deterministic_keypair_hex(81);
    let config = NodeReplicationConfig::new(&dir)
        .unwrap()
        .with_signing_keypair(private, public)
        .unwrap();
    let mut runtime = ReplicationRuntime::new(&config, "node-a").unwrap();
    let mut first = committed_decision(1);
    first.proposer_id = proposer.into();
    let mut second = committed_decision(2);
    second.proposer_id = proposer.into();
    runtime
        .build_local_commit_message("node-a", "world-a", 1000, &first, None, None)
        .unwrap();
    let message = runtime
        .build_local_commit_message("node-a", "world-a", 2000, &second, None, None)
        .unwrap()
        .unwrap();
    (dir, config, message)
}
#[test]
fn legacy_local_commit_gap_restores_exact_original_without_advancing_sequence() {
    let (dir, config, expected) = fixture();
    fs::remove_file(config.commit_message_path(2)).unwrap();
    let index = commit_retention::latest_commit_head_index_path_from_root(&dir, "world-a");
    fs::remove_file(index).unwrap();
    // Legacy crash has no future complete-message outbox.
    let outbox = dir.join("replication_local_commit_node-a.json");
    if outbox.exists() {
        fs::remove_file(outbox).unwrap();
    }
    let runtime = ReplicationRuntime::new(&config, "node-a").unwrap();
    let restored = load_commit_message_from_root(&dir, "world-a", 2)
        .unwrap()
        .expect("missing signed original must recover");
    assert_eq!(
        serde_json::to_vec(&restored).unwrap(),
        serde_json::to_vec(&expected).unwrap()
    );
    assert_eq!(runtime.writer_state.last_sequence, expected.record.sequence);
    assert_eq!(
        load_latest_commit_head_index_height_from_root(&dir, "world-a").unwrap(),
        Some(2)
    );
    drop(runtime);
    fs::remove_dir_all(dir).unwrap();
}

fn remove_signed_tail(dir: &Path, config: &NodeReplicationConfig) {
    fs::remove_file(config.commit_message_path(2)).unwrap();
    let outbox = dir.join("replication_local_commit_node-a.json");
    if outbox.exists() {
        fs::remove_file(outbox).unwrap();
    }
}
#[test]
fn signed_original_recovers_both_sides_of_guard_publication() {
    for applied in [false, true] {
        let (dir, config, expected) = fixture();
        remove_signed_tail(&dir, &config);
        let mut runtime = ReplicationRuntime::from_config(&config, "node-a").unwrap();
        runtime
            .stage_local_commit_original("node-a", &expected)
            .unwrap();
        let outbox = runtime.local_commit_original_path("node-a");
        let original_bytes = |complete: bool, recovered: bool| {
            format!(
                r#"{{"complete":{complete},"recovered":{recovered},"message":{}}}"#,
                serde_json::to_string(&expected).unwrap()
            )
            .into_bytes()
        };
        assert_eq!(fs::read(&outbox).unwrap(), original_bytes(false, false));
        if !applied {
            // Inject the crash before CAS/guard publication, preserving original signed intent.
            runtime.guard.last_sequence = 1;
            runtime.writer_state.last_sequence = 1;
            runtime.writer_state.last_replicated_height = 1;
            runtime.persist_state("node-a").unwrap();
            let index_path = config.store_root().join("files_index.json");
            let mut index: serde_json::Value =
                serde_json::from_slice(&fs::read(&index_path).unwrap()).unwrap();
            index["files"]
                .as_object_mut()
                .unwrap()
                .remove(&expected.record.path);
            fs::write(index_path, serde_json::to_vec(&index).unwrap()).unwrap();
        }
        drop(runtime);
        let restored = ReplicationRuntime::new(&config, "node-a").unwrap();
        let message = load_commit_message_from_root(&dir, "world-a", 2)
            .unwrap()
            .unwrap();
        assert_eq!(fs::read(&outbox).unwrap(), original_bytes(true, true));
        assert_eq!(message, expected);
        assert_eq!(restored.guard.last_sequence, expected.record.sequence);
        assert_eq!(restored.writer_state.last_replicated_height, 2);
        drop(restored);
        let again = ReplicationRuntime::new(&config, "node-a").unwrap();
        assert_eq!(again.writer_state.last_sequence, 2);
        drop(again);
        fs::remove_dir_all(dir).unwrap();
    }
}
#[test]
fn legacy_gap_rejects_non_unique_sequence_and_unfinished_old_amendment() {
    for ambiguous_sequence in [false, true] {
        let (dir, config, _) = fixture();
        remove_signed_tail(&dir, &config);
        let mut runtime = ReplicationRuntime::from_config(&config, "node-a").unwrap();
        if ambiguous_sequence {
            runtime.guard.last_sequence = 3;
            runtime.writer_state.last_sequence = 3;
            runtime.persist_state("node-a").unwrap();
        } else {
            runtime
                .store
                .write_file(
                    "consensus/commits/00000000000000000001.json",
                    b"unfinished old amendment",
                )
                .unwrap();
        }
        drop(runtime);
        assert_commit_recovery_err(
            &ReplicationRuntime::new(&config, "node-a"),
            "ReplicationRuntime::new(&config, \"node-a\")",
        );
        assert!(!config.commit_message_path(2).exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
#[test]
fn legacy_gap_rejects_foreign_world_payload_and_wrong_signer() {
    for foreign_world in [false, true] {
        let (dir, config, _) = fixture();
        remove_signed_tail(&dir, &config);
        let runtime = ReplicationRuntime::from_config(&config, "node-a").unwrap();
        let mut restart_config = config.clone();
        if foreign_world {
            let path = "consensus/commits/00000000000000000002.json";
            let mut p: ReplicatedCommitPayload =
                serde_json::from_slice(&runtime.store.read_file(path).unwrap()).unwrap();
            p.world_id = "foreign-world".into();
            runtime
                .store
                .write_file(path, &serde_json::to_vec(&p).unwrap())
                .unwrap();
        } else {
            let (private, public) = deterministic_keypair_hex(82);
            restart_config = restart_config
                .with_signing_keypair(private, public)
                .unwrap();
        }
        drop(runtime);
        assert_commit_recovery_err(
            &ReplicationRuntime::new(&restart_config, "node-a"),
            "ReplicationRuntime::new(&restart_config, \"node-a\")",
        );
        assert!(!config.commit_message_path(2).exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
#[test]
fn pending_original_rejects_tampering_and_conflicting_signed_height() {
    for conflict in [false, true] {
        let (dir, config, expected) = fixture();
        let runtime = ReplicationRuntime::from_config(&config, "node-a").unwrap();
        runtime
            .stage_local_commit_original("node-a", &expected)
            .unwrap();
        if conflict {
            let mut other = expected.clone();
            other.payload.push(b' ');
            fs::write(
                config.commit_message_path(2),
                serde_json::to_vec(&other).unwrap(),
            )
            .unwrap();
        } else {
            let outbox = runtime.local_commit_original_path("node-a");
            let mut value: serde_json::Value =
                serde_json::from_slice(&fs::read(&outbox).unwrap()).unwrap();
            value["message"]["record"]["sequence"] = 99.into();
            fs::write(outbox, serde_json::to_vec(&value).unwrap()).unwrap();
        }
        drop(runtime);
        assert_commit_recovery_err(
            &ReplicationRuntime::new(&config, "node-a"),
            "ReplicationRuntime::new(&config, \"node-a\")",
        );
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn first_signed_original_preserves_seeded_epoch_before_any_writer_file() {
    let (dir, config, _) = fixture();
    let expected = load_commit_message_from_root(&dir, "world-a", 1)
        .unwrap()
        .unwrap();
    let runtime = ReplicationRuntime::from_config(&config, "node-a").unwrap();
    runtime
        .stage_local_commit_original("node-a", &expected)
        .unwrap();
    drop(runtime);
    for name in [
        "replication_guard.json",
        "replication_writer_state_node-a.json",
        "replication_commit_worlds.json",
    ] {
        let path = dir.join(name);
        if path.exists() {
            fs::remove_file(path).unwrap();
        }
    }
    for name in ["replication_commit_messages", "replication_commit_heads"] {
        fs::remove_dir_all(dir.join(name)).unwrap();
    }
    let store = LocalCasStore::new(config.store_root());
    let index = config.store_root().join("files_index.json");
    let mut value: serde_json::Value = serde_json::from_slice(&fs::read(&index).unwrap()).unwrap();
    value["files"] = serde_json::json!({});
    fs::write(index, serde_json::to_vec(&value).unwrap()).unwrap();
    drop(store);
    let restored = ReplicationRuntime::new(&config, "node-a").unwrap();
    assert_eq!(
        restored.writer_state.writer_epoch,
        expected.record.writer_epoch
    );
    assert_eq!(
        load_commit_message_from_root(&dir, "world-a", 1)
            .unwrap()
            .unwrap(),
        expected
    );
    drop(restored);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn pending_original_checks_cas_even_when_signed_message_and_writer_state_exist() {
    for missing in [false, true] {
        let (dir, config, expected) = fixture();
        let runtime = ReplicationRuntime::from_config(&config, "node-a").unwrap();
        runtime
            .stage_local_commit_original("node-a", &expected)
            .unwrap();
        if missing {
            let path = config.store_root().join("files_index.json");
            let mut index: serde_json::Value =
                serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            index["files"]
                .as_object_mut()
                .unwrap()
                .remove(&expected.record.path);
            fs::write(path, serde_json::to_vec(&index).unwrap()).unwrap();
        } else {
            runtime
                .store
                .write_file(&expected.record.path, b"conflicting CAS")
                .unwrap();
        }
        drop(runtime);
        assert_commit_recovery_err(
            &ReplicationRuntime::new(&config, "node-a"),
            "ReplicationRuntime::new(&config, \"node-a\")",
        );
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn first_original_cannot_lower_an_explicit_zero_counter_epoch() {
    let (dir, config, _) = fixture();
    let expected = load_commit_message_from_root(&dir, "world-a", 1)
        .unwrap()
        .unwrap();
    let mut runtime = ReplicationRuntime::from_config(&config, "node-a").unwrap();
    runtime
        .stage_local_commit_original("node-a", &expected)
        .unwrap();
    runtime.guard = SingleWriterReplicationGuard::default();
    runtime.writer_state.writer_epoch = expected.record.writer_epoch + 1;
    runtime.writer_state.last_sequence = 0;
    runtime.writer_state.last_replicated_height = 0;
    runtime.persist_state("node-a").unwrap();
    let before = fs::read(config.writer_state_path("node-a")).unwrap();
    drop(runtime);
    // Remove the signed original so recovery cannot use the completed-message path.
    fs::remove_file(config.commit_message_path(1)).unwrap();
    fs::remove_file(config.commit_message_path(2)).unwrap();
    fs::remove_dir_all(dir.join("replication_commit_heads")).unwrap();
    let error = ReplicationRuntime::new(&config, "node-a")
        .map_or_else(|e| e, |_| panic!("explicit epoch must reject"));
    assert!(
        matches!(error,NodeError::Replication { reason } if reason.contains("original is not the exact next writer record"))
    );
    assert_eq!(
        before,
        fs::read(config.writer_state_path("node-a")).unwrap()
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn legacy_storage_writer_keeps_the_original_external_proposer() {
    let (dir, config, expected) = fixture_with_proposer("other-proposer");
    remove_signed_tail(&dir, &config);
    let restored = ReplicationRuntime::new(&config, "node-a").unwrap();
    assert_eq!(
        load_commit_message_from_root(&dir, "world-a", 2)
            .unwrap()
            .unwrap(),
        expected
    );
    drop(restored);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn pending_original_never_overwrites_conflicting_cas_before_guard_publication() {
    let (dir, config, expected) = fixture();
    remove_signed_tail(&dir, &config);
    let mut runtime = ReplicationRuntime::from_config(&config, "node-a").unwrap();
    runtime
        .stage_local_commit_original("node-a", &expected)
        .unwrap();
    runtime.guard.last_sequence = 1;
    runtime.writer_state.last_sequence = 1;
    runtime.writer_state.last_replicated_height = 1;
    runtime.persist_state("node-a").unwrap();
    runtime
        .store
        .write_file(&expected.record.path, b"conflicting before guard")
        .unwrap();
    let before = fs::read(config.guard_state_path()).unwrap();
    drop(runtime);
    assert_commit_recovery_err(
        &ReplicationRuntime::new(&config, "node-a"),
        "ReplicationRuntime::new(&config, \"node-a\")",
    );
    assert_eq!(before, fs::read(config.guard_state_path()).unwrap());
    let store = LocalCasStore::new(config.store_root());
    assert_eq!(
        store.read_file(&expected.record.path).unwrap(),
        b"conflicting before guard"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn legacy_gap_rejects_foreign_writer_history_even_with_identical_cas_payload() {
    let (dir, config, _) = fixture();
    remove_signed_tail(&dir, &config);
    let mut foreign = load_commit_message_from_root(&dir, "world-a", 1)
        .unwrap()
        .unwrap();
    let (private, public) = deterministic_keypair_hex(83);
    let signer = ReplicationSigningKey {
        signing_key: signing_key_from_hex(&private).unwrap(),
        public_key_hex: public.clone(),
    };
    foreign.record.writer_id = public.clone();
    foreign.public_key_hex = Some(public);
    foreign.signature_hex = Some(sign_replication_message(&foreign, &signer).unwrap());
    fs::write(
        config.commit_message_path(1),
        serde_json::to_vec(&foreign).unwrap(),
    )
    .unwrap();
    let error = ReplicationRuntime::new(&config, "node-a")
        .map_or_else(|e| e, |_| panic!("foreign writer ambiguity must reject"));
    assert!(matches!(error,NodeError::Replication { reason } if reason.contains("foreign writer")));
    assert!(!config.commit_message_path(2).exists());
    fs::remove_dir_all(dir).unwrap();
}

fn assert_commit_recovery_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: &str,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}

#[test]
fn rejects_unsafe_node_id_path_traversal_across_replication_paths() {
    let (dir, config, expected) = fixture();
    let runtime = ReplicationRuntime::from_config(&config, "node-a").unwrap();
    for bad_node_id in [
        "",
        ".",
        "..",
        "../escape",
        "nested/node",
        "nested\\node",
        "bad\0id",
    ] {
        assert!(ReplicationRuntime::from_config(&config, bad_node_id).is_err());
        assert!(ReplicationRuntime::new(&config, bad_node_id).is_err());
        assert!(
            runtime
                .stage_local_commit_original(bad_node_id, &expected)
                .is_err()
        );
        assert!(
            runtime
                .validate_local_recovery_commit(bad_node_id, &expected)
                .is_err()
        );
        assert!(
            runtime
                .recovered_publication_matches(bad_node_id, &expected)
                .is_err()
        );
    }
    let escaped = dir
        .parent()
        .unwrap()
        .join("replication_writer_state_escape.json");
    let escaped_commit = dir
        .parent()
        .unwrap()
        .join("replication_local_commit_escape.json");
    assert!(!escaped.exists());
    assert!(!escaped_commit.exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn commit_message_pack_entry_roundtrip_and_rollback_preserve_segment_integrity() {
    use std::io::Write as _;
    let (dir, _, _) = fixture();
    let pack_root = dir.join("pack_test_root");
    let oversized =
        vec![b'x'; (commit_retention::MAX_COMMIT_MESSAGE_PACK_ENTRY_BYTES as usize) + 1];
    assert!(
        commit_retention::write_commit_message_pack_entry(&pack_root, 1, &oversized, "oversized")
            .is_err()
    );
    assert!(
        !pack_root.exists(),
        "oversized entry must fail before creating segment directory or file"
    );

    let payload_one = br#"{"height":1,"ok":true}"#;
    let hash_one = blake3_hex(payload_one);
    let ref_one = commit_retention::write_commit_message_pack_entry(
        &pack_root,
        1,
        payload_one,
        hash_one.as_str(),
    )
    .unwrap();
    assert_eq!(ref_one.offset, 0);
    assert_eq!(ref_one.len, payload_one.len() as u64);

    let payload_two = br#"{"height":2,"ok":true}"#;
    let hash_two = blake3_hex(payload_two);
    let ref_two = commit_retention::write_commit_message_pack_entry(
        &pack_root,
        2,
        payload_two,
        hash_two.as_str(),
    )
    .unwrap();
    assert_eq!(ref_two.offset, 8 + payload_one.len() as u64);

    let segment_path = commit_retention::commit_message_pack_segment_path_from_root(
        &pack_root,
        ref_one.segment_id.as_str(),
    );
    let valid_len = fs::metadata(&segment_path).unwrap().len();
    {
        let mut torn = std::fs::OpenOptions::new()
            .append(true)
            .open(&segment_path)
            .unwrap();
        torn.write_all(&[0xde, 0xad, 0xbe, 0xef]).unwrap();
    }
    assert_eq!(fs::metadata(&segment_path).unwrap().len(), valid_len + 4);
    commit_retention::rollback_pack_segment_write(None, &segment_path, valid_len, true);
    assert_eq!(fs::metadata(&segment_path).unwrap().len(), valid_len);
    assert_eq!(
        commit_retention::load_commit_message_pack_entry(&pack_root, &ref_one).unwrap(),
        payload_one
    );
    assert_eq!(
        commit_retention::load_commit_message_pack_entry(&pack_root, &ref_two).unwrap(),
        payload_two
    );

    let new_segment = pack_root.join("fresh.pack");
    fs::write(&new_segment, b"torn").unwrap();
    commit_retention::rollback_pack_segment_write(None, &new_segment, 0, false);
    assert!(!new_segment.exists());
    fs::remove_dir_all(dir).unwrap();
}
