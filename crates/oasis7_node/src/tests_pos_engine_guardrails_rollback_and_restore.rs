use super::synced_rollback_hook::MismatchingRollbackExecutionHook;
use super::*;

#[test]
fn synced_replication_commit_executes_with_payload_node_id() {
    let config =
        NodeConfig::new("node-b", "world-synced-exec-producer", NodeRole::Storage).expect("config");
    let mut engine = PosNodeEngine::new(&config).expect("engine");
    let actions = vec![
        NodeConsensusAction::from_payload(1, "player-a", vec![0x01]).unwrap(),
        NodeConsensusAction::from_payload(2, "player-b", vec![0x02]).unwrap(),
    ];
    let action_root = compute_consensus_action_root(&actions).unwrap();
    let mut payload = super::super::replication_state_reconcile::ReplicationCommitPayload {
        world_id: config.world_id.clone(),
        node_id: "node-a".to_string(),
        proposer_id: None,
        height: 1,
        slot: 1,
        epoch: 0,
        block_hash: "block-1".to_string(),
        action_root: action_root.clone(),
        actions: actions.clone(),
        committed_at_ms: 1_000,
        execution_block_hash: Some("exec-block-1".to_string()),
        execution_state_root: Some("exec-state-1".to_string()),
        execution_checkpoint: None,
        lineage_envelope: None,
    };
    let contexts = Arc::new(Mutex::new(Vec::new()));
    let mut hook = RecordingExecutionHook {
        contexts: Arc::clone(&contexts),
    };

    let original_actions = payload.actions.as_ptr();
    let original_child = payload.actions[0].payload_cbor.as_ptr();
    let (block_hash, committed_at_ms) = engine
        .execute_synced_replication_commit(&config.world_id, &mut payload, Some(&mut hook))
        .expect("execute synced replication commit");
    assert!(payload.actions.is_empty());
    assert_eq!(payload.node_id, "node-a");
    assert_eq!(payload.action_root, action_root);
    assert_eq!(block_hash, payload.block_hash);
    assert_eq!(committed_at_ms, payload.committed_at_ms);
    engine
        .record_synced_replication_height(payload.height, block_hash, committed_at_ms)
        .expect("record synced replication height");

    let contexts = contexts.lock().expect("recorded contexts");
    assert_eq!(contexts.len(), 1);
    assert_eq!(contexts[0].node_id, "node-a");
    assert_ne!(contexts[0].node_id, config.node_id);
    assert_eq!(contexts[0].committed_actions, actions);
    assert_eq!(contexts[0].committed_actions.as_ptr(), original_actions);
    assert_eq!(
        contexts[0].committed_actions[0].payload_cbor.as_ptr(),
        original_child
    );
    assert_eq!(contexts[0].action_root, action_root);
}

#[test]
fn local_proposer_rolls_back_execution_when_replication_checkpoint_export_fails() {
    let world_id = "world-local-replication-rollback";
    let dir = temp_dir("local-replication-rollback");
    let validators = vec![PosValidator {
        validator_id: "node-a".to_string(),
        stake: 100,
    }];
    let config = NodeConfig::new("node-a", world_id, NodeRole::Sequencer)
        .expect("config")
        .with_pos_config(signed_pos_config_with_signer_seeds(
            validators,
            &[("node-a", 71)],
        ))
        .expect("pos config")
        .with_auto_attest_all_validators(true)
        .with_replication(signed_replication_config(dir.clone(), 71));
    let mut engine = PosNodeEngine::new(&config).expect("engine");
    let mut replication = ReplicationRuntime::new(
        config.replication.as_ref().expect("replication"),
        config.node_id.as_str(),
    )
    .expect("replication runtime");
    let mut first_hook = RecordingExecutionHook {
        contexts: Arc::new(Mutex::new(Vec::new())),
    };
    engine
        .tick(
            &config.node_id,
            &config.world_id,
            1_000,
            None,
            Some(&mut replication),
            None,
            None,
            Vec::new(),
            Some(&mut first_hook),
        )
        .expect("first tick should commit");
    assert_eq!(engine.committed_height, 1);
    assert_eq!(engine.last_execution_height, 1);
    assert_eq!(
        replication
            .latest_persisted_commit_height(world_id)
            .expect("latest persisted height"),
        1
    );

    let commits = Arc::new(Mutex::new(Vec::new()));
    let restores = Arc::new(Mutex::new(Vec::new()));
    let mut failing_hook = FailingCheckpointExportExecutionHook {
        commits: Arc::clone(&commits),
        restores: Arc::clone(&restores),
    };
    let err = engine
        .tick(
            &config.node_id,
            &config.world_id,
            2_000,
            None,
            Some(&mut replication),
            None,
            None,
            Vec::new(),
            Some(&mut failing_hook),
        )
        .expect_err("replication checkpoint export failure should fail the tick");

    assert!(
        matches!(err, NodeError::Execution { ref reason } if reason.contains("forced checkpoint export failure at height 2")),
        "unexpected error: {err:?}"
    );
    assert_eq!(commits.lock().expect("commits").as_slice(), &[2]);
    assert_eq!(
        restores.lock().expect("restores").as_slice(),
        &[(config.world_id.clone(), 1)]
    );
    assert_eq!(engine.committed_height, 1);
    assert_eq!(engine.last_execution_height, 1);
    assert_eq!(
        engine.last_execution_block_hash.as_deref(),
        Some("exec-block-1")
    );
    assert_eq!(
        engine.last_execution_state_root.as_deref(),
        Some("exec-state-1")
    );
    assert!(engine.execution_binding_for_height(2).is_none());
    assert_eq!(
        replication
            .latest_persisted_commit_height(world_id)
            .expect("latest persisted height"),
        1
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn synced_replication_commit_rolls_back_execution_on_peer_hash_mismatch() {
    check_peer_mismatch_rollback(Vec::new());
}

#[test]
fn synced_replication_rolls_back_after_transferring_original_actions() {
    let action = NodeConsensusAction::from_payload(1, "player-a", vec![0x01]).unwrap();
    check_peer_mismatch_rollback(vec![action]);
}

fn check_peer_mismatch_rollback(actions: Vec<NodeConsensusAction>) {
    let original = actions.as_ptr();
    let child = actions.first().map(|action| action.payload_cbor.as_ptr());
    let expected = actions.clone();
    let config =
        NodeConfig::new("node-b", "world-synced-exec-rollback", NodeRole::Storage).expect("config");
    let mut engine = PosNodeEngine::new(&config).expect("engine");
    engine.last_execution_height = 7;
    engine.last_execution_block_hash = Some("exec-block-7".to_string());
    engine.last_execution_state_root = Some("exec-state-7".to_string());
    engine.remember_execution_binding_for_height(7);
    let payload = super::super::replication_state_reconcile::ReplicationCommitPayload {
        world_id: config.world_id.clone(),
        node_id: "node-a".to_string(),
        proposer_id: None,
        height: 8,
        slot: 8,
        epoch: 0,
        block_hash: "block-8".to_string(),
        action_root: compute_consensus_action_root(&actions).unwrap(),
        actions,
        committed_at_ms: 8_000,
        execution_block_hash: Some("peer-exec-block-8".to_string()),
        execution_state_root: Some("peer-exec-state-8".to_string()),
        execution_checkpoint: None,
        lineage_envelope: None,
    };
    let restores = Arc::new(Mutex::new(Vec::new()));
    let mut hook = MismatchingRollbackExecutionHook {
        received: Vec::new(),
        restores: Arc::clone(&restores),
    };

    let err = engine
        .apply_synced_replication_commit(&config.world_id, payload, Some(&mut hook))
        .expect_err("peer execution mismatch should fail");

    assert!(
        matches!(err, NodeError::Replication { ref reason } if reason.contains("execution hash validation failed")),
        "unexpected error: {err:?}"
    );
    assert_eq!(hook.received, expected);
    if let Some(child) = child {
        assert_eq!(hook.received.as_ptr(), original);
        assert_eq!(hook.received[0].payload_cbor.as_ptr(), child);
    }
    assert_eq!(engine.last_execution_height, 7);
    assert_eq!(
        engine.last_execution_block_hash.as_deref(),
        Some("exec-block-7")
    );
    assert_eq!(
        engine.last_execution_state_root.as_deref(),
        Some("exec-state-7")
    );
    assert!(engine.execution_binding_for_height(8).is_none());
    assert_eq!(
        restores.lock().expect("restore calls").as_slice(),
        &[(config.world_id.clone(), 7)]
    );
}

#[test]
fn synced_replication_commit_rolls_back_execution_when_peer_hashes_missing_after_replay() {
    let config = NodeConfig::new(
        "node-b",
        "world-synced-exec-missing-peer-hashes",
        NodeRole::Storage,
    )
    .expect("config");
    let mut engine = PosNodeEngine::new(&config).expect("engine");
    engine.last_execution_height = 7;
    engine.last_execution_block_hash = Some("exec-block-7".to_string());
    engine.last_execution_state_root = Some("exec-state-7".to_string());
    engine.remember_execution_binding_for_height(7);
    let payload = super::super::replication_state_reconcile::ReplicationCommitPayload {
        world_id: config.world_id.clone(),
        node_id: "node-a".to_string(),
        proposer_id: None,
        height: 8,
        slot: 8,
        epoch: 0,
        block_hash: "block-8".to_string(),
        action_root: empty_action_root(),
        actions: Vec::new(),
        committed_at_ms: 8_000,
        execution_block_hash: None,
        execution_state_root: None,
        execution_checkpoint: None,
        lineage_envelope: None,
    };
    let restores = Arc::new(Mutex::new(Vec::new()));
    let mut hook = MismatchingRollbackExecutionHook {
        received: Vec::new(),
        restores: Arc::clone(&restores),
    };

    let err = engine
        .apply_synced_replication_commit(&config.world_id, payload, Some(&mut hook))
        .expect_err("missing peer execution hashes after replay should fail");

    assert!(
        matches!(err, NodeError::Replication { ref reason } if reason.contains("execution hash validation failed after replay")
            && reason.contains("missing execution hashes")),
        "unexpected error: {err:?}"
    );
    assert_eq!(engine.last_execution_height, 7);
    assert_eq!(
        engine.last_execution_block_hash.as_deref(),
        Some("exec-block-7")
    );
    assert_eq!(
        engine.last_execution_state_root.as_deref(),
        Some("exec-state-7")
    );
    assert!(engine.execution_binding_for_height(8).is_none());
    assert_eq!(
        restores.lock().expect("restore calls").as_slice(),
        &[(config.world_id.clone(), 7)]
    );
}

#[test]
fn sequencer_restore_state_snapshot_rejects_committed_head_ahead_of_execution() {
    let config =
        NodeConfig::new("node-a", "world-restore-gap", NodeRole::Sequencer).expect("config");
    let mut engine = PosNodeEngine::new(&config).expect("engine");
    engine.committed_height = 9;
    engine.network_committed_height = 10;
    engine.next_height = 11;
    engine.next_slot = 3;

    let snapshot = super::super::pos_state_store::PosNodeStateSnapshot {
        next_height: 6,
        next_slot: 5,
        last_observed_slot: 5,
        missed_slot_count: 0,
        last_observed_tick: 5,
        missed_tick_count: 0,
        committed_height: 5,
        network_committed_height: 5,
        last_broadcast_proposal_height: 0,
        last_broadcast_local_attestation_height: 0,
        last_broadcast_committed_height: 0,
        last_committed_block_hash: Some("committed-5".to_string()),
        last_execution_height: 3,
        last_execution_block_hash: Some("exec-3".to_string()),
        last_execution_state_root: Some("state-3".to_string()),
    };

    let err = engine
        .restore_state_snapshot(snapshot, None)
        .expect_err("sequencer snapshot must fail when committed head is ahead of execution");

    assert!(
        matches!(err, NodeError::Replication { reason } if reason.contains("committed_height=5") && reason.contains("last_execution_height=3"))
    );
    assert_eq!(engine.committed_height, 9);
    assert_eq!(engine.network_committed_height, 10);
    assert_eq!(engine.next_height, 11);
    assert_eq!(engine.next_slot, 3);
}

#[test]
fn restore_state_snapshot_clamps_future_clock_state_when_fixed_genesis_is_configured() {
    for (world_id, role, slot, tick) in [
        ("world-restore-clock-clamp", NodeRole::Sequencer, 77, 777),
        ("world-restore-clock-advance", NodeRole::Observer, 1, 10),
    ] {
        let mut config = NodeConfig::new("node-a", world_id, role).expect("config");
        config.pos_config.slot_duration_ms = 100;
        config.pos_config.ticks_per_slot = 10;
        config.pos_config.slot_clock_genesis_unix_ms = Some(1_000);
        let mut engine = PosNodeEngine::new(&config).expect("engine");
        let snapshot = super::super::pos_state_store::PosNodeStateSnapshot {
            next_height: 4,
            next_slot: slot,
            last_observed_slot: slot,
            missed_slot_count: 0,
            last_observed_tick: tick,
            missed_tick_count: 0,
            committed_height: 3,
            network_committed_height: 3,
            last_broadcast_proposal_height: 3,
            last_broadcast_local_attestation_height: 3,
            last_broadcast_committed_height: 3,
            last_committed_block_hash: Some("committed-3".to_string()),
            last_execution_height: 3,
            last_execution_block_hash: Some("exec-3".to_string()),
            last_execution_state_root: Some("state-3".to_string()),
        };
        engine
            .restore_state_snapshot(snapshot, Some(1_230))
            .expect("fixed genesis restore should normalize clock state");
        assert_eq!(
            (
                engine.next_height,
                engine.committed_height,
                engine.network_committed_height,
                engine.next_slot,
                engine.last_observed_slot,
                engine.last_observed_tick,
            ),
            (4, 3, 3, 2, 2, 23)
        );
    }
}

#[test]
fn restore_state_snapshot_clamps_stale_heights_and_broadcast_cursors() {
    let config = NodeConfig::new("node-a", "world-restore-stale-heights", NodeRole::Observer)
        .expect("config");
    let mut engine = PosNodeEngine::new(&config).expect("engine");

    let snapshot = super::super::pos_state_store::PosNodeStateSnapshot {
        next_height: 13_541,
        next_slot: 5,
        last_observed_slot: 5,
        missed_slot_count: 0,
        last_observed_tick: 50,
        missed_tick_count: 0,
        committed_height: 365,
        network_committed_height: 366,
        last_broadcast_proposal_height: 13_541,
        last_broadcast_local_attestation_height: 13_541,
        last_broadcast_committed_height: 13_541,
        last_committed_block_hash: Some("committed-365".to_string()),
        last_execution_height: 365,
        last_execution_block_hash: Some("exec-365".to_string()),
        last_execution_state_root: Some("state-365".to_string()),
    };

    engine
        .restore_state_snapshot(snapshot, None)
        .expect("stale snapshot should reconcile");

    assert_eq!(engine.committed_height, 365);
    assert_eq!(engine.network_committed_height, 366);
    assert_eq!(engine.next_height, 367);
    assert_eq!(engine.last_broadcast_proposal_height, 366);
    assert_eq!(engine.last_broadcast_local_attestation_height, 366);
    assert_eq!(engine.last_broadcast_gossip_committed_height, 365);
    assert_eq!(engine.last_broadcast_network_committed_height, 365);
    assert!(engine.pending.is_none());
}

#[test]
fn sequencer_commit_requires_execution_hook() {
    let config = NodeConfig::new("sequencer-a", "world-a", NodeRole::Sequencer)
        .expect("config")
        .with_tick_interval(Duration::from_millis(10))
        .expect("tick interval");
    let mut runtime = NodeRuntime::new(config);
    runtime.start().expect("start");
    thread::sleep(Duration::from_millis(80));
    runtime.stop().expect("stop");

    let snapshot = runtime.snapshot();
    assert_eq!(snapshot.consensus.committed_height, 0);
    assert!(
        snapshot
            .last_error
            .as_deref()
            .unwrap_or_default()
            .contains("execution hook is required")
    );
}

#[test]
fn runtime_start_and_stop_updates_snapshot() {
    let config = NodeConfig::new("node-a", "world-a", NodeRole::Observer)
        .expect("config")
        .with_tick_interval(Duration::from_millis(10))
        .expect("tick interval");
    let mut runtime = NodeRuntime::new(config);
    runtime.start().expect("start");

    // A tick may publish Pending for the next proposal after a commit.
    // Observe one coherent committed snapshot instead of sampling a fixed phase.
    let deadline = Instant::now() + Duration::from_secs(2);
    let running = loop {
        let snapshot = runtime.snapshot();
        if !snapshot.running
            || snapshot.last_error.is_some()
            || (snapshot.tick_count >= 2
                && snapshot.last_tick_unix_ms.is_some()
                && snapshot.consensus.committed_height >= 1
                && snapshot.consensus.last_status == Some(PosConsensusStatus::Committed))
            || Instant::now() >= deadline
        {
            break snapshot;
        }
        thread::sleep(Duration::from_millis(1));
    };
    runtime.stop().expect("stop");

    assert!(running.running);
    assert!(running.tick_count >= 2);
    assert!(running.last_tick_unix_ms.is_some());
    assert_eq!(running.consensus.mode, NodeConsensusMode::Pos);
    assert!(running.consensus.committed_height >= 1);
    assert_eq!(
        running.consensus.last_status,
        Some(PosConsensusStatus::Committed)
    );
    assert!(running.last_error.is_none());

    let stopped = runtime.snapshot();
    assert!(!stopped.running);
    assert!(stopped.tick_count >= running.tick_count);
}

#[test]
fn runtime_stop_cleans_up_after_worker_join_failure() {
    let socket = UdpSocket::bind("127.0.0.1:0").expect("bind socket");
    let addr = socket.local_addr().expect("addr");
    drop(socket);

    let called = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let config = NodeConfig::new("node-a", "world-join-failure", NodeRole::Observer)
        .expect("config")
        .with_tick_interval(Duration::from_millis(10))
        .expect("tick interval")
        .with_gossip_optional(addr, Vec::new());
    let mut runtime = NodeRuntime::new(config).with_execution_hook(PanicExecutionHook {
        called: Arc::clone(&called),
    });
    runtime.start().expect("start");

    let hook_panicked = wait_until(Instant::now() + Duration::from_secs(1), || {
        called.load(std::sync::atomic::Ordering::SeqCst)
    });
    assert!(hook_panicked, "execution hook did not run before stop");

    let err = runtime
        .stop()
        .expect_err("stop should surface thread join failure");
    assert!(matches!(err, NodeError::ThreadJoinFailed { .. }));
    assert!(!runtime.snapshot().running);

    let config_retry = NodeConfig::new("node-b", "world-join-failure", NodeRole::Observer)
        .expect("retry config")
        .with_tick_interval(Duration::from_millis(10))
        .expect("retry tick interval")
        .with_gossip_optional(addr, Vec::new());
    let mut retry_runtime = NodeRuntime::new(config_retry);
    retry_runtime
        .start()
        .expect("start retry runtime on released socket");
    retry_runtime.stop().expect("stop retry runtime");
}
