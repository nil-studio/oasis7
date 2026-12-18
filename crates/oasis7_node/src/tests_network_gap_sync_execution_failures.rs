use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

struct FailExecutionHook;

impl NodeExecutionHook for FailExecutionHook {
    fn on_commit(
        &mut self,
        context: NodeExecutionCommitContext,
    ) -> Result<NodeExecutionCommitResult, String> {
        Err(format!(
            "forced execution failure at height {}",
            context.height
        ))
    }

    fn restore_to_height(&mut self, _world_id: &str, _height: u64) -> Result<bool, String> {
        Ok(true)
    }
}

struct PassthroughExecutionHook;

impl NodeExecutionHook for PassthroughExecutionHook {
    fn on_commit(
        &mut self,
        context: NodeExecutionCommitContext,
    ) -> Result<NodeExecutionCommitResult, String> {
        Ok(NodeExecutionCommitResult {
            execution_height: context.height,
            execution_block_hash: format!("exec-block-{}", context.height),
            execution_state_root: format!("exec-state-{}", context.height),
        })
    }
}

#[test]
fn local_state_block_reason_requires_deterministic_signature() {
    assert!(
        PosNodeEngine::replication_gap_sync_local_state_blocked_reason(
            "node execution error: execution driver peer mismatch at height 1"
        )
    );
    assert!(
        !PosNodeEngine::replication_gap_sync_local_state_blocked_reason(
            "node execution error: temporary execution driver unavailable"
        )
    );
}

struct ExecutionFailureCursorFixture {
    dir_remote: std::path::PathBuf,
    dir_local: std::path::PathBuf,
    world_id: String,
    local_replication_config: super::replication::NodeReplicationConfig,
    endpoint: ReplicationNetworkEndpoint,
    engine: PosNodeEngine,
    replication: super::replication::ReplicationRuntime,
    fetch_commit_calls: Arc<AtomicUsize>,
    fetch_blob_calls: Arc<AtomicUsize>,
}

impl ExecutionFailureCursorFixture {
    fn new(label: &str, remote_seed: u8, local_seed: u8) -> Self {
        let dir_remote = temp_dir(&format!("{label}-remote"));
        let dir_local = temp_dir(&format!("{label}-local"));
        let world_id = format!("world-{label}");
        let network: Arc<
            dyn oasis7_proto::distributed_net::DistributedNetwork<WorldError> + Send + Sync,
        > = Arc::new(TestInMemoryNetwork::default());
        let (_, remote_public_key_hex) = deterministic_keypair_hex(remote_seed);
        let pos_config = signed_pos_config_with_signer_seeds(
            vec![PosValidator {
                validator_id: "node-a".to_string(),
                stake: 100,
            }],
            &[("node-a", remote_seed)],
        );
        let local_replication_config = signed_replication_config(dir_local.clone(), local_seed)
            .with_remote_writer_allowlist(vec![remote_public_key_hex])
            .expect("local remote writer allowlist");
        let config = NodeConfig::new("node-b", world_id.as_str(), NodeRole::Observer)
            .expect("config")
            .with_tick_interval(Duration::from_millis(10))
            .expect("tick")
            .with_pos_config(pos_config)
            .expect("pos config")
            .with_replication(local_replication_config.clone());
        let handle = NodeReplicationNetworkHandle::new(Arc::clone(&network));
        let endpoint = ReplicationNetworkEndpoint::new(
            &handle,
            world_id.as_str(),
            false,
            &config.network_policy,
        )
        .expect("endpoint");
        let mut remote_replication = super::replication::ReplicationRuntime::new(
            &signed_replication_config(dir_remote.clone(), remote_seed),
            "node-a",
        )
        .expect("remote replication runtime");
        let decision = PosDecision {
            height: 1,
            slot: 0,
            epoch: 0,
            proposer_id: "node-a".to_string(),
            status: PosConsensusStatus::Committed,
            block_hash: "block-1".to_string(),
            action_root: empty_action_root(),
            committed_actions: Vec::new(),
            approved_stake: 100,
            rejected_stake: 0,
            required_stake: 67,
            total_stake: 100,
        };
        let message = remote_replication
            .build_local_commit_message("node-a", world_id.as_str(), 1_000, &decision, None, None)
            .expect("build local commit message")
            .expect("commit payload");
        let expected_hash = message.record.content_hash.clone();
        let expected_blob = message.payload.clone();
        let fetch_commit_calls = Arc::new(AtomicUsize::new(0));
        let fetch_blob_calls = Arc::new(AtomicUsize::new(0));
        network
            .register_handler(
                super::replication::REPLICATION_FETCH_COMMIT_PROTOCOL,
                Box::new({
                    let message = message.clone();
                    let fetch_commit_calls = Arc::clone(&fetch_commit_calls);
                    move |_payload| {
                        fetch_commit_calls.fetch_add(1, Ordering::SeqCst);
                        serde_json::to_vec(&super::replication::FetchCommitResponse {
                            found: true,
                            message: Some(message.clone()),
                            lineage_envelope: None,
                        })
                        .map_err(|err| {
                            WorldError::DistributedValidationFailed {
                                reason: format!("encode fetch commit response failed: {err}"),
                            }
                        })
                    }
                }),
            )
            .expect("register fetch commit handler");
        network
            .register_handler(
                super::replication::REPLICATION_FETCH_BLOB_PROTOCOL,
                Box::new({
                    let fetch_blob_calls = Arc::clone(&fetch_blob_calls);
                    move |payload| {
                        fetch_blob_calls.fetch_add(1, Ordering::SeqCst);
                        let request =
                            serde_json::from_slice::<super::replication::FetchBlobRequest>(payload)
                                .map_err(|err| WorldError::DistributedValidationFailed {
                                    reason: format!("decode fetch blob request failed: {err}"),
                                })?;
                        serde_json::to_vec(&super::replication::FetchBlobResponse {
                            found: request.content_hash == expected_hash,
                            range_offset_bytes: None,
                            range_complete: None,
                            blob: (request.content_hash == expected_hash)
                                .then(|| expected_blob.clone()),
                        })
                        .map_err(|err| {
                            WorldError::DistributedValidationFailed {
                                reason: format!("encode fetch blob response failed: {err}"),
                            }
                        })
                    }
                }),
            )
            .expect("register fetch blob handler");
        let engine = PosNodeEngine::new(&config).expect("engine");
        let replication =
            super::replication::ReplicationRuntime::new(&local_replication_config, "node-b")
                .expect("local replication runtime");
        Self {
            dir_remote,
            dir_local,
            world_id,
            local_replication_config,
            endpoint,
            engine,
            replication,
            fetch_commit_calls,
            fetch_blob_calls,
        }
    }

    fn assert_failed_without_cursor_advance(&self, err: NodeError) {
        assert!(
            matches!(err, NodeError::Execution { ref reason } if reason.contains("forced execution failure at height 1")),
            "unexpected execution failure error: {err:?}"
        );
        assert_eq!(self.engine.replication_persisted_height, 0);
        assert_eq!(self.engine.committed_height, 0);
        assert_eq!(
            self.replication
                .latest_persisted_commit_height(self.world_id.as_str())
                .expect("latest persisted height after failed execution"),
            0
        );
        assert!(
            self.replication
                .load_commit_message_by_height(self.world_id.as_str(), 1)
                .expect("load persisted commit after failed execution")
                .is_none()
        );
        assert_eq!(self.fetch_commit_calls.load(Ordering::SeqCst), 1);
        assert_eq!(self.fetch_blob_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            self.engine.last_replication_gap_sync_blocked_height,
            Some(1)
        );
        let blocked_reason = self
            .engine
            .last_replication_gap_sync_blocked_reason
            .as_deref()
            .unwrap_or("");
        assert!(
            blocked_reason.contains("replication gap sync local state blocked")
                && blocked_reason.contains("forced execution failure at height 1"),
            "{:?}",
            self.engine.last_replication_gap_sync_blocked_reason
        );
        let reopened_replication =
            super::replication::ReplicationRuntime::new(&self.local_replication_config, "node-b")
                .expect("reopen local replication runtime");
        assert_eq!(
            reopened_replication
                .latest_persisted_commit_height(self.world_id.as_str())
                .expect("reopened latest persisted height after failed execution"),
            0
        );
    }

    fn assert_quarantined_without_refetch_and_cleanup(self) {
        assert_eq!(
            self.fetch_commit_calls.load(Ordering::SeqCst),
            1,
            "deterministic local-state failure should not keep fetching commits"
        );
        assert_eq!(
            self.fetch_blob_calls.load(Ordering::SeqCst),
            1,
            "deterministic local-state failure should not keep fetching blobs"
        );
        let _ = fs::remove_dir_all(&self.dir_remote);
        let _ = fs::remove_dir_all(&self.dir_local);
    }
}

#[test]
fn successor_probe_does_not_advance_replication_cursor_when_execution_fails() {
    let mut fixture =
        ExecutionFailureCursorFixture::new("successor-probe-execution-fail", 150, 151);
    let mut hook = FailExecutionHook;
    let err = fixture
        .engine
        .maybe_hold_proposal_for_replication_successor_probe(
            &fixture.endpoint,
            "node-b",
            fixture.world_id.as_str(),
            1_000,
            Some(&mut fixture.replication),
            Some(&mut hook),
        )
        .expect_err("probe should surface execution failure");
    fixture.assert_failed_without_cursor_advance(err);
    fixture
        .engine
        .maybe_hold_proposal_for_replication_successor_probe(
            &fixture.endpoint,
            "node-b",
            fixture.world_id.as_str(),
            1_001,
            Some(&mut fixture.replication),
            Some(&mut hook),
        )
        .expect("blocked deterministic successor probe retry should be locally quarantined");
    fixture.assert_quarantined_without_refetch_and_cleanup();
}

#[test]
fn gap_sync_does_not_advance_replication_cursor_when_execution_fails() {
    let mut fixture = ExecutionFailureCursorFixture::new("gap-sync-execution-fail", 152, 153);
    fixture.engine.network_committed_height = 1;
    let mut hook = FailExecutionHook;
    let err = fixture
        .engine
        .sync_missing_replication_commits(
            &fixture.endpoint,
            "node-b",
            fixture.world_id.as_str(),
            Some(&mut fixture.replication),
            Some(&mut hook),
        )
        .expect_err("gap sync should surface execution failure");
    fixture.assert_failed_without_cursor_advance(err);
    fixture
        .engine
        .sync_missing_replication_commits(
            &fixture.endpoint,
            "node-b",
            fixture.world_id.as_str(),
            Some(&mut fixture.replication),
            Some(&mut hook),
        )
        .expect("blocked deterministic gap sync retry should be locally quarantined");
    fixture.assert_quarantined_without_refetch_and_cleanup();
}

#[test]
fn out_of_order_replication_ingest_does_not_advance_contiguous_persisted_cursor() {
    let dir_remote = temp_dir("out-of-order-repl-ingest-remote");
    let dir_local = temp_dir("out-of-order-repl-ingest-local");
    let world_id = "world-out-of-order-repl-ingest";
    let network: Arc<
        dyn oasis7_proto::distributed_net::DistributedNetwork<WorldError> + Send + Sync,
    > = Arc::new(TestInMemoryNetwork::default());
    let (_, remote_public_key_hex) = deterministic_keypair_hex(154);
    let pos_config = signed_pos_config_with_signer_seeds(
        vec![PosValidator {
            validator_id: "node-a".to_string(),
            stake: 100,
        }],
        &[("node-a", 154)],
    );
    let local_replication_config = signed_replication_config(dir_local.clone(), 155)
        .with_remote_writer_allowlist(vec![remote_public_key_hex])
        .expect("local remote writer allowlist");
    let config = NodeConfig::new("node-b", world_id, NodeRole::Sequencer)
        .expect("config")
        .with_tick_interval(Duration::from_millis(10))
        .expect("tick")
        .with_pos_config(pos_config)
        .expect("pos config")
        .with_replication(local_replication_config.clone());
    let handle = NodeReplicationNetworkHandle::new(Arc::clone(&network));
    let endpoint = ReplicationNetworkEndpoint::new(&handle, world_id, true, &config.network_policy)
        .expect("endpoint");
    let mut remote_replication = super::replication::ReplicationRuntime::new(
        &signed_replication_config(dir_remote.clone(), 154),
        "node-a",
    )
    .expect("remote replication runtime");

    for height in [1_u64, 3_u64] {
        let decision = PosDecision {
            height,
            slot: height - 1,
            epoch: 0,
            proposer_id: "node-a".to_string(),
            status: PosConsensusStatus::Committed,
            block_hash: format!("block-{height}"),
            action_root: empty_action_root(),
            committed_actions: Vec::new(),
            approved_stake: 100,
            rejected_stake: 0,
            required_stake: 67,
            total_stake: 100,
        };
        let execution_block_hash = format!("exec-block-{height}");
        let execution_state_root = format!("exec-state-{height}");
        let message = remote_replication
            .build_local_commit_message(
                "node-a",
                world_id,
                1_000 + height as i64,
                &decision,
                Some(execution_block_hash.as_str()),
                Some(execution_state_root.as_str()),
            )
            .expect("build local commit message")
            .expect("commit payload");
        network
            .publish(
                super::network_bridge::default_replication_topic(world_id).as_str(),
                serde_json::to_vec(&message)
                    .expect("serialize replication message")
                    .as_slice(),
            )
            .expect("publish replication message");
    }

    let mut engine = PosNodeEngine::new(&config).expect("engine");
    let mut replication =
        super::replication::ReplicationRuntime::new(&local_replication_config, "node-b")
            .expect("local replication runtime");
    let mut hook = PassthroughExecutionHook;
    engine
        .ingest_network_replications(
            &endpoint,
            "node-b",
            world_id,
            Some(&mut replication),
            Some(&mut hook),
        )
        .expect("ingest replication messages");

    assert_eq!(engine.replication_persisted_height, 1);
    assert_eq!(engine.committed_height, 1);
    assert_eq!(
        replication
            .latest_persisted_commit_height(world_id)
            .expect("latest persisted commit height"),
        1,
        "out-of-order replication ingest must not advance the persisted cursor past the contiguous boundary",
    );

    let _ = fs::remove_dir_all(&dir_remote);
    let _ = fs::remove_dir_all(&dir_local);
}
