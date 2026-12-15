use super::*;

struct PanicExecutionHook {
    called: Arc<std::sync::atomic::AtomicBool>,
}

impl NodeExecutionHook for PanicExecutionHook {
    fn on_commit(
        &mut self,
        _context: NodeExecutionCommitContext,
    ) -> Result<NodeExecutionCommitResult, String> {
        self.called.store(true, std::sync::atomic::Ordering::SeqCst);
        panic!("panic execution hook");
    }
}

struct GapWaitingExecutionHook;

impl NodeExecutionHook for GapWaitingExecutionHook {
    fn on_commit(
        &mut self,
        _context: NodeExecutionCommitContext,
    ) -> Result<NodeExecutionCommitResult, String> {
        Err(format!(
            "{}: last_applied=0 incoming=8 predecessor=7",
            EXECUTION_MISSING_PREDECESSOR_RECORD_SIGNATURE
        ))
    }
}

struct RecordingExecutionHook {
    contexts: Arc<Mutex<Vec<NodeExecutionCommitContext>>>,
}

impl NodeExecutionHook for RecordingExecutionHook {
    fn on_commit(
        &mut self,
        context: NodeExecutionCommitContext,
    ) -> Result<NodeExecutionCommitResult, String> {
        let result = NodeExecutionCommitResult {
            execution_height: context.height,
            execution_block_hash: format!("exec-block-{}", context.height),
            execution_state_root: format!("exec-state-{}", context.height),
        };
        self.contexts
            .lock()
            .expect("recording execution contexts")
            .push(context);
        Ok(result)
    }
}

struct MismatchingRollbackExecutionHook {
    received: Vec<NodeConsensusAction>,
    restores: Arc<Mutex<Vec<(String, u64)>>>,
}

impl NodeExecutionHook for MismatchingRollbackExecutionHook {
    fn on_commit(
        &mut self,
        context: NodeExecutionCommitContext,
    ) -> Result<NodeExecutionCommitResult, String> {
        self.received = context.committed_actions;
        Ok(NodeExecutionCommitResult {
            execution_height: context.height,
            execution_block_hash: format!("local-exec-block-{}", context.height),
            execution_state_root: format!("local-exec-state-{}", context.height),
        })
    }

    fn restore_to_height(&mut self, world_id: &str, height: u64) -> Result<bool, String> {
        self.restores
            .lock()
            .expect("record restore calls")
            .push((world_id.to_string(), height));
        Ok(true)
    }
}

struct FailingCheckpointExportExecutionHook {
    commits: Arc<Mutex<Vec<u64>>>,
    restores: Arc<Mutex<Vec<(String, u64)>>>,
}

impl NodeExecutionHook for FailingCheckpointExportExecutionHook {
    fn on_commit(
        &mut self,
        context: NodeExecutionCommitContext,
    ) -> Result<NodeExecutionCommitResult, String> {
        self.commits
            .lock()
            .expect("record execution commits")
            .push(context.height);
        Ok(NodeExecutionCommitResult {
            execution_height: context.height,
            execution_block_hash: format!("exec-block-{}", context.height),
            execution_state_root: format!("exec-state-{}", context.height),
        })
    }

    fn restore_to_height(&mut self, world_id: &str, height: u64) -> Result<bool, String> {
        self.restores
            .lock()
            .expect("record restore calls")
            .push((world_id.to_string(), height));
        Ok(true)
    }

    fn export_checkpoint_bundle(
        &mut self,
        height: u64,
    ) -> Result<Option<NodeExecutionCheckpointBundle>, String> {
        Err(format!("forced checkpoint export failure at height {height}"))
    }
}

#[test]
fn pos_engine_commits_single_validator_head() {
    let config = NodeConfig::new("node-a", "world-a", NodeRole::Observer).expect("config");
    let mut engine = PosNodeEngine::new(&config).expect("engine");

    let snapshot = engine
        .tick(
            &config.node_id,
            &config.world_id,
            1_000,
            None,
            None,
            None,
            None,
            Vec::new(),
            None,
        )
        .expect("tick");
    assert_eq!(snapshot.consensus_snapshot.mode, NodeConsensusMode::Pos);
    assert_eq!(snapshot.consensus_snapshot.latest_height, 1);
    assert_eq!(snapshot.consensus_snapshot.committed_height, 1);
    assert_eq!(
        snapshot.consensus_snapshot.last_status,
        Some(PosConsensusStatus::Committed)
    );
    assert_eq!(snapshot.consensus_snapshot.slot, 1);
}

#[test]
fn pos_engine_generates_chain_hashed_block_ids() {
    let config = NodeConfig::new("node-a", "world-hash", NodeRole::Observer).expect("config");
    let mut engine = PosNodeEngine::new(&config).expect("engine");

    let first = engine
        .tick(
            &config.node_id,
            &config.world_id,
            1_000,
            None,
            None,
            None,
            None,
            Vec::new(),
            None,
        )
        .expect("first tick");
    let second = engine
        .tick(
            &config.node_id,
            &config.world_id,
            2_000,
            None,
            None,
            None,
            None,
            Vec::new(),
            None,
        )
        .expect("second tick");

    let first_hash = first
        .consensus_snapshot
        .last_block_hash
        .as_deref()
        .expect("first hash should exist");
    let second_hash = second
        .consensus_snapshot
        .last_block_hash
        .as_deref()
        .expect("second hash should exist");
    assert_eq!(first_hash.len(), 64);
    assert_eq!(second_hash.len(), 64);
    assert!(first_hash.chars().all(|ch| ch.is_ascii_hexdigit()));
    assert!(second_hash.chars().all(|ch| ch.is_ascii_hexdigit()));
    assert_ne!(first_hash, second_hash);
    assert!(!first_hash.contains(":h"));
}

#[test]
fn pos_engine_stays_pending_without_peer_votes_when_auto_attest_disabled() {
    let config = NodeConfig::new("node-a", "world-a", NodeRole::Observer)
        .expect("config")
        .with_pos_validators(multi_validators())
        .expect("validators")
        .with_auto_attest_all_validators(false);
    let mut engine = PosNodeEngine::new(&config).expect("engine");

    for offset in 0..12 {
        let snapshot = engine
            .tick(
                &config.node_id,
                &config.world_id,
                2_000 + offset,
                None,
                None,
                None,
                None,
                Vec::new(),
                None,
            )
            .expect("tick");
        assert_eq!(snapshot.consensus_snapshot.committed_height, 0);
    }
}

#[test]
fn pos_engine_non_expected_proposer_does_not_open_local_proposal() {
    let validators = multi_validators();
    let probe_config = NodeConfig::new("node-a", "world-non-proposer-probe", NodeRole::Sequencer)
        .expect("probe config")
        .with_pos_validators(validators.clone())
        .expect("probe validators");
    let probe_engine = PosNodeEngine::new(&probe_config).expect("probe engine");
    let expected = probe_engine
        .expected_proposer(0)
        .expect("expected proposer for slot 0");
    let non_proposer = validators
        .iter()
        .map(|validator| validator.validator_id.as_str())
        .find(|validator_id| *validator_id != expected)
        .expect("non proposer");

    let config = NodeConfig::new(
        non_proposer,
        "world-non-proposer-probe",
        NodeRole::Sequencer,
    )
    .expect("config")
    .with_pos_validators(validators)
    .expect("validators")
    .with_auto_attest_all_validators(true);
    let mut engine = PosNodeEngine::new(&config).expect("engine");

    let snapshot = engine
        .tick(
            &config.node_id,
            &config.world_id,
            1_000,
            None,
            None,
            None,
            None,
            Vec::new(),
            None,
        )
        .expect("tick");

    assert_eq!(snapshot.consensus_snapshot.latest_height, 0);
    assert_eq!(snapshot.consensus_snapshot.committed_height, 0);
    assert_eq!(engine.committed_height, 0);
    assert!(engine.pending.is_none());
}

#[test]
fn pos_engine_non_expected_proposer_keeps_pending_consensus_actions_queued() {
    let validators = multi_validators();
    let probe_config = NodeConfig::new("node-a", "world-non-proposer-queue", NodeRole::Sequencer)
        .expect("probe config")
        .with_pos_validators(validators.clone())
        .expect("probe validators");
    let probe_engine = PosNodeEngine::new(&probe_config).expect("probe engine");
    let expected = probe_engine
        .expected_proposer(0)
        .expect("expected proposer for slot 0");
    let non_proposer = validators
        .iter()
        .map(|validator| validator.validator_id.as_str())
        .find(|validator_id| *validator_id != expected)
        .expect("non proposer");

    let config = NodeConfig::new(
        non_proposer,
        "world-non-proposer-queue",
        NodeRole::Sequencer,
    )
    .expect("config")
    .with_pos_validators(validators)
    .expect("validators")
    .with_auto_attest_all_validators(true);
    let mut engine = PosNodeEngine::new(&config).expect("engine");
    let queued = NodeConsensusAction::from_payload(7, config.player_id.clone(), vec![7_u8])
        .expect("queued action");
    engine.pending_consensus_actions.insert(7, queued);

    let snapshot = engine
        .tick(
            &config.node_id,
            &config.world_id,
            1_000,
            None,
            None,
            None,
            None,
            Vec::new(),
            None,
        )
        .expect("tick");

    assert_eq!(snapshot.consensus_snapshot.latest_height, 0);
    assert_eq!(snapshot.consensus_snapshot.committed_height, 0);
    assert_eq!(engine.pending_consensus_actions.len(), 1);
    assert!(engine.pending_consensus_actions.contains_key(&7));
}

#[test]
fn release_triad_sequencer_only_all_auto_attest_makes_progress_before_first_chaos() {
    let sequencer_id = "soak-triad_distributed-probe-sequencer";
    let mut pos_config = NodePosConfig::ethereum_like(vec![
        PosValidator {
            validator_id: sequencer_id.to_string(),
            stake: 50,
        },
        PosValidator {
            validator_id: "soak-triad_distributed-probe-storage".to_string(),
            stake: 30,
        },
        PosValidator {
            validator_id: "soak-triad_distributed-probe-observer".to_string(),
            stake: 20,
        },
    ]);
    pos_config.slot_duration_ms = 12_000;
    pos_config.ticks_per_slot = 10;
    pos_config.proposal_tick_phase = 9;
    pos_config.adaptive_tick_scheduler_enabled = false;
    pos_config.max_past_slot_lag = 256;

    let config = NodeConfig::new(
        sequencer_id,
        "world-release-triad-sequencer-only",
        NodeRole::Sequencer,
    )
    .expect("config")
    .with_pos_config(pos_config)
    .expect("pos config")
    .with_auto_attest_all_validators(true)
    .with_require_execution_on_commit(false);
    let mut engine = PosNodeEngine::new(&config).expect("engine");

    for now_ms in (0..90_000).step_by(200) {
        engine
            .tick(
                &config.node_id,
                &config.world_id,
                now_ms,
                None,
                None,
                None,
                None,
                Vec::new(),
                None,
            )
            .expect("tick");
        if engine.committed_height > 0 {
            return;
        }
    }

    let expected_proposers = (0..8)
        .map(|slot| {
            format!(
                "{slot}:{}",
                engine
                    .expected_proposer(slot)
                    .unwrap_or_else(|| "<none>".to_string())
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    panic!("release triad sequencer did not commit before first chaos; expected_proposers={expected_proposers}");
}

#[test]
fn pos_engine_apply_decision_rejects_height_overflow_without_state_mutation() {
    let config =
        NodeConfig::new("node-a", "world-overflow-apply", NodeRole::Observer).expect("config");
    let mut engine = PosNodeEngine::new(&config).expect("engine");
    engine.committed_height = 41;
    engine.network_committed_height = 43;
    engine.next_height = 44;
    engine.pending = Some(PendingProposal {
        height: 44,
        slot: 7,
        epoch: 0,
        opened_at_ms: 100,
        proposer_id: "node-a".to_string(),
        block_hash: "pending-block".to_string(),
        action_root: empty_action_root(),
        committed_actions: Vec::new(),
        attestations: std::collections::BTreeMap::new(),
        approved_stake: 100,
        rejected_stake: 0,
        status: PosConsensusStatus::Pending,
    });

    let decision = PosDecision {
        height: u64::MAX,
        slot: 8,
        epoch: 0,
        proposer_id: "node-a".to_string(),
        status: PosConsensusStatus::Committed,
        block_hash: "overflow-block".to_string(),
        action_root: empty_action_root(),
        committed_actions: Vec::new(),
        approved_stake: 100,
        rejected_stake: 0,
        required_stake: 67,
        total_stake: 100,
    };

    let err = engine
        .apply_decision(&decision)
        .expect_err("height overflow must fail");
    assert!(
        matches!(err, NodeError::Consensus { reason } if reason.contains("decision.height overflow"))
    );
    assert_eq!(engine.committed_height, 41);
    assert_eq!(engine.network_committed_height, 43);
    assert_eq!(engine.next_height, 44);
    assert_eq!(
        engine
            .pending
            .as_ref()
            .map(|proposal| proposal.block_hash.as_str()),
        Some("pending-block")
    );
    assert!(engine.last_committed_block_hash.is_none());
}

#[test]
fn pending_far_ahead_proposal_waits_for_gap_sync_before_local_attestation_or_commit() {
    let validators = multi_validators();
    let config = NodeConfig::new("node-a", "world-gap-guard", NodeRole::Sequencer)
        .expect("config")
        .with_pos_validators(validators)
        .expect("validators")
        .with_auto_attest_all_validators(true);
    let mut engine = PosNodeEngine::new(&config).expect("engine");
    engine.committed_height = 3;
    engine.next_height = 4;
    engine.pending = Some(PendingProposal {
        height: 9,
        slot: 12,
        epoch: 0,
        opened_at_ms: 100,
        proposer_id: "node-b".to_string(),
        block_hash: "remote-gap-block".to_string(),
        action_root: empty_action_root(),
        committed_actions: Vec::new(),
        attestations: std::collections::BTreeMap::new(),
        approved_stake: 100,
        rejected_stake: 0,
        status: PosConsensusStatus::Pending,
    });

    let decision = engine
        .advance_pending_attestations(200)
        .expect("advance pending");

    assert_eq!(decision.status, PosConsensusStatus::Pending);
    assert_eq!(engine.committed_height, 3);
    let pending = engine.pending.as_ref().expect("pending proposal retained");
    assert_eq!(pending.height, 9);
    assert!(!pending.attestations.contains_key("node-a"));
    assert_eq!(pending.approved_stake, 100);
}

#[test]
fn lagging_replication_cursor_holds_local_consensus_participation() {
    let config = NodeConfig::new("node-a", "world-participation-hold", NodeRole::Sequencer)
        .expect("config")
        .with_pos_validators(vec![PosValidator {
            validator_id: "node-a".to_string(),
            stake: 100,
        }])
        .expect("validators")
        .with_auto_attest_all_validators(true);
    let mut engine = PosNodeEngine::new(&config).expect("engine");
    engine.committed_height = 4;
    engine.next_height = 5;
    engine.network_committed_height = 30;
    engine.replication_persisted_height = 4;
    engine.last_replication_gap_sync_blocked_height = Some(5);

    let result = engine
        .tick(
            &config.node_id,
            &config.world_id,
            1_000,
            None,
            None,
            None,
            None,
            Vec::new(),
            None,
        )
        .expect("tick");

    assert_eq!(
        result.consensus_snapshot.last_status,
        Some(PosConsensusStatus::Pending)
    );
    assert!(engine.pending.is_none());
    assert_eq!(engine.committed_height, 4);
    assert_eq!(engine.next_height, 5);
}

#[test]
fn pos_engine_ingest_proposal_rejects_slot_overflow_without_partial_state() {
    let config =
        NodeConfig::new("node-a", "world-overflow-proposal", NodeRole::Observer).expect("config");
    let mut engine = PosNodeEngine::new(&config).expect("engine");
    engine.next_height = 5;
    engine.next_slot = 3;

    let message = GossipProposalMessage {
        version: 1,
        world_id: config.world_id.clone(),
        node_id: config.node_id.clone(),
        player_id: config.player_id.clone(),
        proposer_id: config.node_id.clone(),
        height: 8,
        slot: u64::MAX,
        epoch: 0,
        block_hash: "proposal-overflow".to_string(),
        action_root: empty_action_root(),
        actions: Vec::new(),
        proposed_at_ms: 1_234,
        public_key_hex: None,
        signature_hex: None,
    };

    let err = engine
        .ingest_proposal_message(config.world_id.as_str(), &message, u64::MAX)
        .expect_err("slot overflow must fail");
    assert!(
        matches!(err, NodeError::Consensus { reason } if reason.contains("proposal.slot overflow"))
    );
    assert_eq!(engine.next_height, 5);
    assert_eq!(engine.next_slot, 3);
    assert!(engine.pending.is_none());
}

#[test]
fn pos_engine_restore_state_snapshot_rejects_overflow_without_partial_state() {
    let config =
        NodeConfig::new("node-a", "world-overflow-restore", NodeRole::Observer).expect("config");
    let mut engine = PosNodeEngine::new(&config).expect("engine");
    engine.committed_height = 9;
    engine.network_committed_height = 10;
    engine.next_height = 11;
    engine.next_slot = 3;
    engine.pending = Some(PendingProposal {
        height: 11,
        slot: 3,
        epoch: 0,
        opened_at_ms: 200,
        proposer_id: "node-a".to_string(),
        block_hash: "pending-restore".to_string(),
        action_root: empty_action_root(),
        committed_actions: Vec::new(),
        attestations: std::collections::BTreeMap::new(),
        approved_stake: 100,
        rejected_stake: 0,
        status: PosConsensusStatus::Pending,
    });

    let snapshot = super::pos_state_store::PosNodeStateSnapshot {
        next_height: 0,
        next_slot: 77,
        last_observed_slot: 77,
        missed_slot_count: 0,
        last_observed_tick: 77,
        missed_tick_count: 0,
        committed_height: u64::MAX,
        network_committed_height: u64::MAX,
        last_broadcast_proposal_height: 0,
        last_broadcast_local_attestation_height: 0,
        last_broadcast_committed_height: 0,
        last_committed_block_hash: Some("unexpected".to_string()),
        last_execution_height: 0,
        last_execution_block_hash: None,
        last_execution_state_root: None,
    };

    let err = engine
        .restore_state_snapshot(snapshot, None)
        .expect_err("committed height overflow must fail");
    assert!(
        matches!(err, NodeError::Replication { reason } if reason.contains("committed_height"))
    );
    assert_eq!(engine.committed_height, 9);
    assert_eq!(engine.network_committed_height, 10);
    assert_eq!(engine.next_height, 11);
    assert_eq!(engine.next_slot, 3);
    assert_eq!(
        engine
            .pending
            .as_ref()
            .map(|proposal| proposal.block_hash.as_str()),
        Some("pending-restore")
    );
}

#[test]
fn sequencer_commit_binding_rejects_missing_execution_hashes() {
    let config = NodeConfig::new("node-b", "world-missing-exec-binding", NodeRole::Sequencer)
        .expect("config");
    let engine = PosNodeEngine::new(&config).expect("engine");

    let err = engine
        .commit_execution_binding_for_height(1)
        .expect_err("sequencer commit binding must require execution hashes");

    assert!(
        matches!(err, NodeError::Consensus { reason } if reason.contains("missing execution binding"))
    );
}

#[test]
fn synced_non_sequencer_commit_does_not_create_binding_without_local_execution() {
    let config = NodeConfig::new("node-b", "world-synced-exec-binding", NodeRole::Storage)
        .expect("config");
    let mut engine = PosNodeEngine::new(&config).expect("engine");
    let payload = super::replication_state_reconcile::ReplicationCommitPayload {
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
        execution_block_hash: Some("exec-block-8".to_string()),
        execution_state_root: Some("exec-state-8".to_string()),
        execution_checkpoint: None,
    lineage_envelope: None,
    };
    let mut hook = GapWaitingExecutionHook;

    engine
        .apply_synced_replication_commit(&config.world_id, payload, Some(&mut hook))
        .expect("apply synced replication commit");

    assert_eq!(engine.last_execution_height, 0);
    assert_eq!(engine.commit_execution_binding_for_height(8).expect("binding"), (None, None));
    assert!(engine.execution_binding_for_height(8).is_none());
}

#[test]
fn synced_replication_commit_executes_with_payload_node_id() {
    let config = NodeConfig::new("node-b", "world-synced-exec-producer", NodeRole::Storage)
        .expect("config");
    let mut engine = PosNodeEngine::new(&config).expect("engine");
    let actions = vec![
        NodeConsensusAction::from_payload(1, "player-a", vec![0x01]).unwrap(),
        NodeConsensusAction::from_payload(2, "player-b", vec![0x02]).unwrap(),
    ];
    let action_root = compute_consensus_action_root(&actions).unwrap();
    let mut payload = super::replication_state_reconcile::ReplicationCommitPayload {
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
    let config = NodeConfig::new("node-b", "world-synced-exec-rollback", NodeRole::Storage)
        .expect("config");
    let mut engine = PosNodeEngine::new(&config).expect("engine");
    engine.last_execution_height = 7;
    engine.last_execution_block_hash = Some("exec-block-7".to_string());
    engine.last_execution_state_root = Some("exec-state-7".to_string());
    engine.remember_execution_binding_for_height(7);
    let payload = super::replication_state_reconcile::ReplicationCommitPayload {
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
    let payload = super::replication_state_reconcile::ReplicationCommitPayload {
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

    let snapshot = super::pos_state_store::PosNodeStateSnapshot {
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
    let mut config = NodeConfig::new("node-a", "world-restore-clock-clamp", NodeRole::Sequencer)
        .expect("config");
    config.pos_config.slot_duration_ms = 100;
    config.pos_config.ticks_per_slot = 10;
    config.pos_config.slot_clock_genesis_unix_ms = Some(1_000);
    let mut engine = PosNodeEngine::new(&config).expect("engine");

    let snapshot = super::pos_state_store::PosNodeStateSnapshot {
        next_height: 4,
        next_slot: 77,
        last_observed_slot: 77,
        missed_slot_count: 0,
        last_observed_tick: 777,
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
        .expect("fixed genesis restore should clamp future clock state");

    assert_eq!(engine.next_height, 4);
    assert_eq!(engine.committed_height, 3);
    assert_eq!(engine.network_committed_height, 3);
    assert_eq!(engine.next_slot, 2);
    assert_eq!(engine.last_observed_slot, 2);
    assert_eq!(engine.last_observed_tick, 23);
}

#[test]
fn restore_state_snapshot_advances_stale_clock_state_when_fixed_genesis_is_configured() {
    let mut config = NodeConfig::new("node-a", "world-restore-clock-advance", NodeRole::Observer)
        .expect("config");
    config.pos_config.slot_duration_ms = 100;
    config.pos_config.ticks_per_slot = 10;
    config.pos_config.slot_clock_genesis_unix_ms = Some(1_000);
    let mut engine = PosNodeEngine::new(&config).expect("engine");

    let snapshot = super::pos_state_store::PosNodeStateSnapshot {
        next_height: 4,
        next_slot: 1,
        last_observed_slot: 1,
        missed_slot_count: 0,
        last_observed_tick: 10,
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
        .expect("fixed genesis restore should advance stale clock state");

    assert_eq!(engine.next_height, 4);
    assert_eq!(engine.committed_height, 3);
    assert_eq!(engine.network_committed_height, 3);
    assert_eq!(engine.next_slot, 2);
    assert_eq!(engine.last_observed_slot, 2);
    assert_eq!(engine.last_observed_tick, 23);
}

#[test]
fn restore_state_snapshot_clamps_stale_heights_and_broadcast_cursors() {
    let config = NodeConfig::new("node-a", "world-restore-stale-heights", NodeRole::Observer)
        .expect("config");
    let mut engine = PosNodeEngine::new(&config).expect("engine");

    let snapshot = super::pos_state_store::PosNodeStateSnapshot {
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
    assert!(snapshot
        .last_error
        .as_deref()
        .unwrap_or_default()
        .contains("execution hook is required"));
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
