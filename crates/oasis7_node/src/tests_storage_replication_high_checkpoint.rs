use super::*;
use oasis7_proto::distributed::WorldHeadAnnounce;
use oasis7_proto::distributed_checkpoint_lineage::CheckpointLineageHeadV1;
use oasis7_proto::distributed_dht::DistributedDht;

struct GapWaitingExecutionHook;

impl NodeExecutionHook for GapWaitingExecutionHook {
    fn on_commit(
        &mut self,
        context: NodeExecutionCommitContext,
    ) -> Result<NodeExecutionCommitResult, String> {
        Err(format!(
            "{} at height {}",
            EXECUTION_MISSING_PREDECESSOR_RECORD_SIGNATURE, context.height
        ))
    }
}

struct CheckpointInstallingExecutionHook {
    installed: Vec<u64>,
}

impl NodeExecutionHook for CheckpointInstallingExecutionHook {
    fn on_commit(
        &mut self,
        context: NodeExecutionCommitContext,
    ) -> Result<NodeExecutionCommitResult, String> {
        Err(format!(
            "{} at height {}",
            EXECUTION_MISSING_PREDECESSOR_RECORD_SIGNATURE, context.height
        ))
    }

    fn install_checkpoint_bundle(
        &mut self,
        context: NodeExecutionCheckpointInstallContext,
        bundle: NodeExecutionCheckpointBundle,
    ) -> Result<NodeExecutionCommitResult, String> {
        if bundle.height != context.height
            || bundle.execution_block_hash != context.execution_block_hash
            || bundle.execution_state_root != context.execution_state_root
        {
            return Err("checkpoint bundle mismatch".to_string());
        }
        self.installed.push(context.height);
        Ok(NodeExecutionCommitResult {
            execution_height: context.height,
            execution_block_hash: context.execution_block_hash,
            execution_state_root: context.execution_state_root,
        })
    }
}

struct CheckpointExportingExecutionHook {
    bundles: std::collections::BTreeMap<u64, NodeExecutionCheckpointBundle>,
}

impl NodeExecutionHook for CheckpointExportingExecutionHook {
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

    fn export_checkpoint_bundle(
        &mut self,
        height: u64,
    ) -> Result<Option<NodeExecutionCheckpointBundle>, String> {
        Ok(self.bundles.get(&height).cloned())
    }
}

pub(crate) fn test_execution_checkpoint_bundle(
    height: u64,
    execution_block_hash: &str,
    execution_state_root: &str,
) -> NodeExecutionCheckpointBundle {
    let snapshot_bytes =
        format!("checkpoint-snapshot-{height}-{execution_state_root}").into_bytes();
    NodeExecutionCheckpointBundle {
        height,
        execution_block_hash: execution_block_hash.to_string(),
        execution_state_root: execution_state_root.to_string(),
        manifest_json: br#"{"test":"manifest"}"#.to_vec(),
        blobs: vec![NodeExecutionCheckpointBlob {
            content_hash: oasis7_distfs::blake3_hex(snapshot_bytes.as_slice()),
            bytes: snapshot_bytes,
        }],
    }
}

#[test]
fn fetch_commit_exports_checkpoints_only_for_head_or_checkpoint_boundaries() {
    assert!(!should_export_checkpoint_for_fetch_commit(65, 16_715));
    assert!(should_export_checkpoint_for_fetch_commit(16_715, 16_715));
    assert!(should_export_checkpoint_for_fetch_commit(16_704, 16_715));
    assert!(should_export_checkpoint_for_fetch_commit(16_672, 16_715));
}

fn committed_decision(height: u64, approved_stake: u64, required_stake: u64) -> PosDecision {
    PosDecision {
        height,
        slot: height,
        epoch: 0,
        proposer_id: "node-a".to_string(),
        status: PosConsensusStatus::Committed,
        block_hash: format!("block-{height}"),
        action_root: empty_action_root(),
        committed_actions: Vec::new(),
        approved_stake,
        rejected_stake: 0,
        required_stake,
        total_stake: 100,
    }
}

#[test]
fn observer_gap_sync_installs_exported_checkpoint_for_legacy_commit_payload() {
    let _nonce_lock =
        super::storage_replication_first_ready_checkpoint_tests::lock_checkpoint_probe_nonce();
    let world_id = "world-gap-sync-exported-legacy-checkpoint";
    let dir_a = temp_dir("gap-sync-exported-legacy-checkpoint-a");
    let dir_b = temp_dir("gap-sync-exported-legacy-checkpoint-b");
    let dir_c = temp_dir("gap-sync-exported-legacy-checkpoint-c");
    let (_, public_key_a) = deterministic_keypair_hex(246);
    let (_, public_key_b) = deterministic_keypair_hex(247);
    let (_, public_key_c) = deterministic_keypair_hex(248);
    let pos_config = signed_pos_config_with_signer_seeds(
        vec![PosValidator {
            validator_id: "node-a".to_string(),
            stake: 100,
        }],
        &[("node-a", 246)],
    );
    let replication_config_a = signed_replication_config(dir_a.clone(), 246)
        .with_remote_writer_allowlist(vec![public_key_b.clone()])
        .expect("allowlist a")
        .with_fetch_requester_allowlist(vec![public_key_b.clone()])
        .expect("fetch allowlist a");
    let replication_config_b = signed_replication_config(dir_b.clone(), 247)
        .with_remote_writer_allowlist(vec![public_key_c.clone()])
        .expect("allowlist b")
        .with_fetch_requester_allowlist(vec![public_key_c.clone()])
        .expect("fetch allowlist b");
    let replication_config_c = signed_replication_config(dir_c.clone(), 248)
        .with_remote_writer_allowlist(vec![public_key_a.clone()])
        .expect("allowlist c")
        .with_fetch_requester_allowlist(vec![public_key_b.clone()])
        .expect("fetch allowlist c");
    let config_a = NodeConfig::new("node-a", world_id, NodeRole::Sequencer)
        .expect("config a")
        .with_pos_config(pos_config.clone())
        .expect("pos config a")
        .with_replication(replication_config_a.clone());
    let config_b = NodeConfig::new("node-b", world_id, NodeRole::Observer)
        .expect("config b")
        .with_pos_config(pos_config)
        .expect("pos config b")
        .with_replication(replication_config_b.clone());

    let high_height = REPLICATION_GAP_SYNC_MAX_HEIGHTS_PER_POLL + 32;
    let mut replication_a =
        ReplicationRuntime::new(config_a.replication.as_ref().expect("repl a"), "node-a")
            .expect("runtime a");
    let mut replication_c =
        ReplicationRuntime::new(&replication_config_c, "node-c").expect("runtime c");
    for height in 1..=high_height {
        let decision = committed_decision(height, 100, 67);
        let message = replication_a
            .build_local_commit_message(
                "node-a",
                world_id,
                6_500 + i64::try_from(height).expect("height fits i64"),
                &decision,
                Some(format!("exec-block-{height}").as_str()),
                Some(format!("exec-state-{height}").as_str()),
            )
            .expect("build legacy local message")
            .expect("message");
        replication_c
            .apply_remote_message("node-c", world_id, &message)
            .expect("storage provider applies sequencer commit");
    }

    let network: Arc<
        dyn oasis7_proto::distributed_net::DistributedNetwork<WorldError> + Send + Sync,
    > = Arc::new(TestInMemoryNetwork::default());
    let mut bundles = std::collections::BTreeMap::new();
    bundles.insert(
        high_height,
        test_execution_checkpoint_bundle(
            high_height,
            format!("exec-block-{high_height}").as_str(),
            format!("exec-state-{high_height}").as_str(),
        ),
    );
    let export_hook: Arc<Mutex<Box<dyn NodeExecutionHook>>> =
        Arc::new(Mutex::new(Box::new(CheckpointExportingExecutionHook {
            bundles,
        })));
    register_replication_fetch_handlers_with_checkpoint_export(
        &NodeReplicationNetworkHandle::new(Arc::clone(&network)),
        &replication_config_c,
        "node-c",
        world_id,
        &config_a.network_policy,
        Some(export_hook),
    )
    .expect("register fetch handlers");
    let handle_b = NodeReplicationNetworkHandle::new(Arc::clone(&network));
    let endpoint_b =
        ReplicationNetworkEndpoint::new(&handle_b, world_id, false, &config_b.network_policy)
            .expect("endpoint b");
    let mut replication_b =
        ReplicationRuntime::new(config_b.replication.as_ref().expect("repl b"), "node-b")
            .expect("runtime b");
    let mut engine_b = PosNodeEngine::new(&config_b).expect("engine b");
    engine_b.network_committed_height = high_height;
    let mut install_hook = CheckpointInstallingExecutionHook {
        installed: Vec::new(),
    };

    let result = engine_b.sync_missing_replication_commits(
        &endpoint_b,
        "node-b",
        world_id,
        Some(&mut replication_b),
        Some(&mut install_hook),
    );
    assert!(
        result.is_err(),
        "provider-exported legacy payload without source lineage must fail closed: {result:?}"
    );
    assert!(install_hook.installed.is_empty());
    assert_eq!(engine_b.committed_height, 0);
    assert_eq!(engine_b.replication_persisted_height, 0);
    assert_eq!(engine_b.last_execution_height, 0);
    assert!(
        replication_b
            .load_commit_message_by_height(world_id, 1)
            .expect("load low height")
            .is_none()
    );

    let _ = fs::remove_dir_all(&dir_a);
    let _ = fs::remove_dir_all(&dir_b);
    let _ = fs::remove_dir_all(&dir_c);
}

struct SparseHighCheckpointFixture {
    world_id: String,
    dir_a: std::path::PathBuf,
    dir_b: std::path::PathBuf,
    config_a: NodeConfig,
    config_b: NodeConfig,
    replication_a: ReplicationRuntime,
    replication_b: ReplicationRuntime,
    engine_b: PosNodeEngine,
    network: Arc<dyn oasis7_proto::distributed_net::DistributedNetwork<WorldError> + Send + Sync>,
    queued_height_one_message: Option<super::replication::GossipReplicationMessage>,
}

impl SparseHighCheckpointFixture {
    fn new(
        label: &str,
        seed_a: u8,
        seed_b: u8,
        max_height: u64,
        checkpoint_height: Option<u64>,
        prune_below_height: u64,
        base_ts_ms: i64,
    ) -> Self {
        let world_id = format!("world-gap-sync-{label}");
        let dir_a = temp_dir(&format!("gap-sync-{label}-a"));
        let dir_b = temp_dir(&format!("gap-sync-{label}-b"));
        let (_, public_key_a) = deterministic_keypair_hex(seed_a);
        let (_, public_key_b) = deterministic_keypair_hex(seed_b);
        let pos_config = signed_pos_config_with_signer_seeds(
            vec![PosValidator {
                validator_id: "node-a".to_string(),
                stake: 100,
            }],
            &[("node-a", seed_a)],
        );
        let replication_config_a = signed_replication_config(dir_a.clone(), seed_a)
            .with_remote_writer_allowlist(vec![public_key_b.clone()])
            .expect("allowlist a")
            .with_fetch_requester_allowlist(vec![public_key_b])
            .expect("fetch allowlist a");
        let replication_config_b = signed_replication_config(dir_b.clone(), seed_b)
            .with_remote_writer_allowlist(vec![public_key_a.clone()])
            .expect("allowlist b")
            .with_fetch_requester_allowlist(vec![public_key_a])
            .expect("fetch allowlist b");
        let config_a = NodeConfig::new("node-a", world_id.as_str(), NodeRole::Sequencer)
            .expect("config a")
            .with_pos_config(pos_config.clone())
            .expect("pos config a")
            .with_replication(replication_config_a.clone());
        let config_b = NodeConfig::new("node-b", world_id.as_str(), NodeRole::Observer)
            .expect("config b")
            .with_pos_config(pos_config)
            .expect("pos config b")
            .with_replication(replication_config_b);

        let mut replication_a =
            ReplicationRuntime::new(config_a.replication.as_ref().expect("repl a"), "node-a")
                .expect("runtime a");
        let mut queued_height_one_message = None;
        for height in 1..=max_height {
            let decision = committed_decision(height, 100, 67);
            let execution_block_hash = format!("exec-block-{height}");
            let execution_state_root = format!("exec-state-{height}");
            let checkpoint = (checkpoint_height == Some(height)).then(|| {
                test_execution_checkpoint_bundle(
                    height,
                    execution_block_hash.as_str(),
                    execution_state_root.as_str(),
                )
            });
            let message = replication_a
                .build_local_commit_message_with_checkpoint(
                    "node-a",
                    world_id.as_str(),
                    base_ts_ms + i64::try_from(height).expect("height fits i64"),
                    &decision,
                    Some(execution_block_hash.as_str()),
                    Some(execution_state_root.as_str()),
                    checkpoint,
                )
                .expect("build local message")
                .expect("message");
            if height == 1 {
                queued_height_one_message = Some(message);
            }
        }
        for height in 1..prune_below_height {
            std::fs::remove_file(
                dir_a
                    .join("replication_commit_messages")
                    .join(format!("{height:020}.json")),
            )
            .expect("remove pruned low commit");
        }
        let network: Arc<
            dyn oasis7_proto::distributed_net::DistributedNetwork<WorldError> + Send + Sync,
        > = Arc::new(TestInMemoryNetwork::default());
        register_replication_fetch_handlers(
            &NodeReplicationNetworkHandle::new(Arc::clone(&network)),
            &replication_config_a,
            world_id.as_str(),
            &config_a.network_policy,
        )
        .expect("register fetch handlers");
        let replication_b =
            ReplicationRuntime::new(config_b.replication.as_ref().expect("repl b"), "node-b")
                .expect("runtime b");
        let engine_b = PosNodeEngine::new(&config_b).expect("engine b");
        Self {
            world_id,
            dir_a,
            dir_b,
            config_a,
            config_b,
            replication_a,
            replication_b,
            engine_b,
            network,
            queued_height_one_message,
        }
    }

    fn observer_endpoint(
        &self,
        dht: Option<Arc<dyn DistributedDht<WorldError> + Send + Sync>>,
    ) -> ReplicationNetworkEndpoint {
        let mut handle_b = NodeReplicationNetworkHandle::new(Arc::clone(&self.network));
        if let Some(dht) = dht {
            handle_b = handle_b.with_dht(dht);
        }
        ReplicationNetworkEndpoint::new(
            &handle_b,
            self.world_id.as_str(),
            false,
            &self.config_b.network_policy,
        )
        .expect("endpoint b")
    }

    fn cleanup(self) {
        let _ = fs::remove_dir_all(&self.dir_a);
        let _ = fs::remove_dir_all(&self.dir_b);
    }
}

#[test]
fn observer_gap_sync_discovers_matching_and_rejects_mismatched_dht_world_head_checkpoints() {
    let _nonce_lock =
        super::storage_replication_first_ready_checkpoint_tests::lock_checkpoint_probe_nonce();
    for (label, seed_a, seed_b, announced_block_hash, announced_state_root, expect_synced) in [
        ("dht-head", 214_u8, 215_u8, "block-3", "exec-state-3", true),
        (
            "dht-head-mismatch",
            218_u8,
            219_u8,
            "forged-block-3",
            "forged-state-3",
            false,
        ),
    ] {
        let mut fixture =
            SparseHighCheckpointFixture::new(label, seed_a, seed_b, 3, None, 3, 2_500);
        let dht = Arc::new(TestReplicaMaintenanceDht::new(
            "node-a-provider",
            "node-b-provider",
        ));
        dht.put_world_head(
            fixture.world_id.as_str(),
            &WorldHeadAnnounce {
                world_id: fixture.world_id.clone(),
                height: 3,
                block_hash: announced_block_hash.to_string(),
                state_root: announced_state_root.to_string(),
                timestamp_ms: 3_000,
                signature: "test-signature".to_string(),
            },
        )
        .expect("put world head");
        let endpoint_b = fixture.observer_endpoint(Some(dht));
        fixture
            .engine_b
            .sync_missing_replication_commits(
                &endpoint_b,
                "node-b",
                fixture.world_id.as_str(),
                Some(&mut fixture.replication_b),
                None,
            )
            .expect("dht-head high checkpoint sync");

        if expect_synced {
            assert_eq!(fixture.engine_b.network_committed_height, 3);
            assert_eq!(fixture.engine_b.committed_height, 3);
            assert_eq!(fixture.engine_b.replication_persisted_height, 3);
            assert!(
                fixture
                    .replication_b
                    .load_commit_message_by_height(fixture.world_id.as_str(), 1)
                    .expect("load low height")
                    .is_none()
            );
            assert!(
                fixture
                    .replication_b
                    .load_commit_message_by_height(fixture.world_id.as_str(), 3)
                    .expect("load high checkpoint")
                    .is_some()
            );
            assert_eq!(
                fixture.engine_b.last_replication_gap_sync_blocked_height,
                None
            );
        } else {
            assert_eq!(fixture.engine_b.network_committed_height, 0);
            assert_eq!(fixture.engine_b.committed_height, 0);
            assert_eq!(fixture.engine_b.replication_persisted_height, 0);
            assert!(
                fixture
                    .replication_b
                    .load_commit_message_by_height(fixture.world_id.as_str(), 3)
                    .expect("load rejected high checkpoint")
                    .is_none()
            );
            assert_eq!(
                fixture.engine_b.last_replication_gap_sync_blocked_height,
                Some(1)
            );
        }
        fixture.cleanup();
    }
}

#[test]
fn observer_gap_sync_installs_execution_checkpoint_bundle_and_probes_boundary_below_head() {
    let _nonce_lock =
        super::storage_replication_first_ready_checkpoint_tests::lock_checkpoint_probe_nonce();

    // Case 1: lineage-authorized checkpoint at height 3 installs via tick before queued low-height tail replay.
    let mut tick_fixture =
        SparseHighCheckpointFixture::new("execution-checkpoint", 224, 225, 3, Some(3), 3, 5_500);
    let engine_a = PosNodeEngine::new(&tick_fixture.config_a).expect("lineage authority engine");
    super::storage_replication_live_retained_boundary_tests::attach_production_lineage_envelope(
        &mut tick_fixture.replication_a,
        tick_fixture.world_id.as_str(),
        3,
        CheckpointLineageHeadV1 {
            height: 3,
            block_hash: "block-3".to_string(),
            state_root: "exec-state-3".to_string(),
            execution_block_hash: "exec-block-3".to_string(),
            execution_state_root: "exec-state-3".to_string(),
        },
        &[&engine_a],
    );
    let mut endpoint_b = tick_fixture.observer_endpoint(None);
    tick_fixture.engine_b.network_committed_height = 3;
    let mut execution_hook = CheckpointInstallingExecutionHook {
        installed: Vec::new(),
    };
    endpoint_b
        .publish_replication(
            tick_fixture
                .queued_height_one_message
                .as_ref()
                .expect("queue low-height replication before observer tick"),
        )
        .expect("publish low-height replication");
    tick_fixture
        .engine_b
        .tick(
            "node-b",
            tick_fixture.world_id.as_str(),
            6_000,
            None,
            Some(&mut tick_fixture.replication_b),
            Some(&mut endpoint_b),
            None,
            Vec::new(),
            Some(&mut execution_hook),
        )
        .expect("high checkpoint must install before queued low-height tail replay");
    assert_eq!(execution_hook.installed, vec![3]);
    assert_eq!(tick_fixture.engine_b.committed_height, 3);
    assert_eq!(tick_fixture.engine_b.replication_persisted_height, 3);
    assert_eq!(tick_fixture.engine_b.last_execution_height, 3);
    assert_eq!(
        tick_fixture.engine_b.execution_binding_for_height(3),
        Some(("exec-block-3", "exec-state-3"))
    );
    assert_eq!(
        tick_fixture
            .engine_b
            .last_replication_gap_sync_blocked_height,
        None
    );
    tick_fixture.cleanup();

    // Case 2: non-checkpoint head at 70 probes and installs checkpoint boundary at 64.
    let mut boundary_fixture =
        SparseHighCheckpointFixture::new("boundary-below-head", 226, 227, 70, Some(64), 64, 6_000);
    let endpoint_b = boundary_fixture.observer_endpoint(None);
    boundary_fixture.engine_b.network_committed_height = 70;
    let mut boundary_hook = CheckpointInstallingExecutionHook {
        installed: Vec::new(),
    };
    boundary_fixture
        .engine_b
        .sync_missing_replication_commits(
            &endpoint_b,
            "node-b",
            boundary_fixture.world_id.as_str(),
            Some(&mut boundary_fixture.replication_b),
            Some(&mut boundary_hook),
        )
        .expect("boundary checkpoint gap sync");
    assert_eq!(boundary_hook.installed, vec![64]);
    assert_eq!(boundary_fixture.engine_b.committed_height, 64);
    assert_eq!(boundary_fixture.engine_b.replication_persisted_height, 64);
    assert_eq!(boundary_fixture.engine_b.last_execution_height, 64);
    assert_eq!(
        boundary_fixture.engine_b.execution_binding_for_height(64),
        Some(("exec-block-64", "exec-state-64"))
    );
    boundary_fixture.cleanup();
}

#[test]
fn observer_gap_sync_does_not_persist_unverified_or_hookless_sparse_checkpoints() {
    let _nonce_lock =
        super::storage_replication_first_ready_checkpoint_tests::lock_checkpoint_probe_nonce();
    for (label, seed_a, seed_b, checkpoint_at, initial_network_height, use_gap_waiting_hook) in [
        ("peer-head", 216_u8, 217_u8, Some(3_u64), 0_u64, false),
        (
            "checkpoint-no-hook",
            244_u8,
            245_u8,
            Some(3_u64),
            3_u64,
            false,
        ),
        ("execution-history", 216_u8, 217_u8, None, 3_u64, true),
        (
            "unsigned-high-checkpoint",
            164_u8,
            165_u8,
            None,
            3_u64,
            false,
        ),
    ] {
        let mut fixture =
            SparseHighCheckpointFixture::new(label, seed_a, seed_b, 3, checkpoint_at, 3, 3_500);
        let endpoint_b = fixture.observer_endpoint(None);
        fixture.engine_b.network_committed_height = initial_network_height;
        let mut gap_waiting_hook = GapWaitingExecutionHook;
        let hook_opt: Option<&mut dyn NodeExecutionHook> = if use_gap_waiting_hook {
            Some(&mut gap_waiting_hook)
        } else {
            None
        };
        fixture
            .engine_b
            .sync_missing_replication_commits(
                &endpoint_b,
                "node-b",
                fixture.world_id.as_str(),
                Some(&mut fixture.replication_b),
                hook_opt,
            )
            .expect("unverified or hookless sparse checkpoint sync should not panic");

        assert_eq!(fixture.engine_b.committed_height, 0, "case {label}");
        assert_eq!(
            fixture.engine_b.replication_persisted_height, 0,
            "case {label}"
        );
        assert_eq!(fixture.engine_b.last_execution_height, 0, "case {label}");
        assert_eq!(fixture.engine_b.next_height, 1, "case {label}");
        assert!(
            fixture
                .replication_b
                .load_commit_message_by_height(fixture.world_id.as_str(), 1)
                .expect("load missing low height")
                .is_none()
        );
        assert!(
            fixture
                .replication_b
                .load_commit_message_by_height(fixture.world_id.as_str(), 3)
                .expect("load unverified high checkpoint")
                .is_none()
        );
        if checkpoint_at.is_none() || initial_network_height == 0 {
            assert_eq!(
                fixture.engine_b.last_replication_gap_sync_blocked_height,
                Some(1),
                "case {label}"
            );
        }
        fixture.cleanup();
    }
}
