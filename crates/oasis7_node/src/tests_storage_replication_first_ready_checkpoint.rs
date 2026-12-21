use std::fs;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use oasis7_proto::distributed::WorldHeadAnnounce;
use oasis7_proto::distributed_checkpoint_lineage::CheckpointLineageHeadV1;
use oasis7_proto::distributed_dht::DistributedDht;

include!("tests_storage_replication_first_ready_checkpoint_network.rs");

include!("tests_storage_replication_first_ready_checkpoint_support.rs");

pub(super) struct BootstrapBeforeIncrementalHook {
    pub(super) installed: Vec<u64>,
    pub(super) incremental_commits: Vec<u64>,
    pub(super) rollback_heights: Vec<u64>,
}

impl NodeExecutionHook for BootstrapBeforeIncrementalHook {
    fn on_commit(
        &mut self,
        context: NodeExecutionCommitContext,
    ) -> Result<NodeExecutionCommitResult, String> {
        self.incremental_commits.push(context.height);
        Ok(NodeExecutionCommitResult {
            execution_height: context.height,
            execution_block_hash: format!("local-execution-block-{}", context.height),
            execution_state_root: format!("local-execution-state-{}", context.height),
        })
    }

    fn restore_to_height(&mut self, _world_id: &str, height: u64) -> Result<bool, String> {
        self.rollback_heights.push(height);
        Ok(false)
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

pub(super) fn checkpoint_bundle(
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

pub(super) fn committed_decision(height: u64) -> PosDecision {
    PosDecision {
        height,
        slot: height,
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
    }
}

#[test]
fn authenticated_remote_checkpoint_rejects_same_size_corrupt_local_member_before_publication() {
    let world_id = "world-authenticated-remote-checkpoint-corrupt-local-member";
    let dir_a = temp_dir("authenticated-remote-checkpoint-corrupt-local-member-a");
    let dir_b = temp_dir("authenticated-remote-checkpoint-corrupt-local-member-b");
    let (_, public_key_a) = deterministic_keypair_hex(228);
    let (_, public_key_b) = deterministic_keypair_hex(229);
    let pos_config = signed_pos_config_with_signer_seeds(
        vec![PosValidator {
            validator_id: "node-a".to_string(),
            stake: 100,
        }],
        &[("node-a", 228)],
    );
    let replication_config_a = signed_replication_config(dir_a.clone(), 228)
        .with_remote_writer_allowlist(vec![public_key_b.clone()])
        .expect("allowlist a")
        .with_fetch_requester_allowlist(vec![public_key_b])
        .expect("fetch allowlist a");
    let replication_config_b = signed_replication_config(dir_b.clone(), 229)
        .with_remote_writer_allowlist(vec![public_key_a.clone()])
        .expect("allowlist b")
        .with_fetch_requester_allowlist(vec![public_key_a])
        .expect("fetch allowlist b");
    let config_a = NodeConfig::new("node-a", world_id, NodeRole::Sequencer)
        .expect("config a")
        .with_pos_config(pos_config.clone())
        .expect("pos config a")
        .with_replication(replication_config_a.clone());
    let config_b = NodeConfig::new("node-b", world_id, NodeRole::Observer)
        .expect("config b")
        .with_pos_config(pos_config)
        .expect("pos config b")
        .with_require_execution_on_commit(true)
        .with_replication(replication_config_b.clone());
    let bundle = checkpoint_bundle(64, "exec-block-64", "exec-state-64");
    let replication_a =
        ReplicationRuntime::new(config_a.replication.as_ref().expect("repl a"), "node-a")
            .expect("runtime a");
    let descriptor = replication_a
        .store_execution_checkpoint_bundle(&bundle)
        .expect("store remote checkpoint closure");
    let corrupt_hash = descriptor
        .blobs
        .first()
        .expect("checkpoint blob ref")
        .content_hash
        .clone();
    let corrupt_bytes = vec![0_u8; bundle.blobs.first().expect("checkpoint blob").bytes.len()];
    assert_ne!(
        oasis7_distfs::blake3_hex(corrupt_bytes.as_slice()),
        corrupt_hash,
        "fixture must contain a same-size, wrong-hash local CAS member"
    );

    let replication_b =
        ReplicationRuntime::new(config_b.replication.as_ref().expect("repl b"), "node-b")
            .expect("runtime b");
    fs::create_dir_all(dir_b.join("store").join("blobs")).expect("create local CAS blob directory");
    fs::write(
        dir_b
            .join("store")
            .join("blobs")
            .join(format!("{corrupt_hash}.blob")),
        corrupt_bytes.as_slice(),
    )
    .expect("seed corrupt local CAS member");
    replication_b
        .store_blob_by_hash(
            descriptor.manifest_ref.as_str(),
            bundle.manifest_json.as_slice(),
        )
        .expect("seed valid local checkpoint manifest");

    let network: Arc<
        dyn oasis7_proto::distributed_net::DistributedNetwork<WorldError> + Send + Sync,
    > = Arc::new(FirstReadyHeadCheckpointNetwork {
        inner: Arc::new(TestInMemoryNetwork::default()),
        fetch_protocols: Arc::new(Mutex::new(Vec::new())),
    });
    // Leave the advertised provider route without a fetch handler to model an
    // unavailable authenticated refetch while the local manifest remains valid.
    let dht = Arc::new(TestReplicaMaintenanceDht::new(
        "remote-checkpoint-provider",
        "local-checkpoint-provider",
    ));
    let handle_b = NodeReplicationNetworkHandle::new(Arc::clone(&network))
        .with_dht(dht.clone())
        .with_local_provider_id("local-checkpoint-provider");
    let endpoint_b =
        ReplicationNetworkEndpoint::new(&handle_b, world_id, false, &config_b.network_policy)
            .expect("fresh observer endpoint");
    let mut engine_b = PosNodeEngine::new(&config_b).expect("fresh observer engine");

    let result = engine_b.fetch_execution_checkpoint_bundle(
        &endpoint_b,
        world_id,
        &replication_b,
        &descriptor,
        true,
    );
    assert!(
        result.is_err(),
        "unavailable authenticated refetch must fail closed before publication: {result:?}"
    );
    assert!(
        dht.published_records().is_empty(),
        "invalid checkpoint closure must not advertise any provider records: {:?}",
        dht.published_records()
    );

    let _ = fs::remove_dir_all(&dir_a);
    let _ = fs::remove_dir_all(&dir_b);
}

#[test]
fn fresh_observer_discovers_checkpoint_after_first_ready_replication_head() {
    let _nonce_lock = lock_checkpoint_probe_nonce();
    let world_id = "world-gap-sync-first-ready-checkpoint-head";
    let dir_a = temp_dir("gap-sync-first-ready-checkpoint-head-a");
    let dir_b = temp_dir("gap-sync-first-ready-checkpoint-head-b");
    let (_, public_key_a) = deterministic_keypair_hex(182);
    let (_, public_key_b) = deterministic_keypair_hex(183);
    let pos_config = signed_pos_config_with_signer_seeds(
        vec![PosValidator {
            validator_id: "node-a".to_string(),
            stake: 100,
        }],
        &[("node-a", 182)],
    );
    let replication_config_a = signed_replication_config(dir_a.clone(), 182)
        .with_remote_writer_allowlist(vec![public_key_b.clone()])
        .expect("allowlist a")
        .with_fetch_requester_allowlist(vec![public_key_b])
        .expect("fetch allowlist a");
    let replication_config_b = signed_replication_config(dir_b.clone(), 183)
        .with_remote_writer_allowlist(vec![public_key_a.clone()])
        .expect("allowlist b")
        .with_fetch_requester_allowlist(vec![public_key_a])
        .expect("fetch allowlist b");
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
    let checkpoint_height = 3;
    let execution_block_hash = format!("exec-block-{checkpoint_height}");
    let execution_state_root = format!("exec-state-{checkpoint_height}");
    let mut replication_a =
        ReplicationRuntime::new(config_a.replication.as_ref().expect("repl a"), "node-a")
            .expect("runtime a");
    let checkpoint_message = replication_a
        .build_local_commit_message_with_checkpoint(
            "node-a",
            world_id,
            5_800,
            &committed_decision(checkpoint_height),
            Some(execution_block_hash.as_str()),
            Some(execution_state_root.as_str()),
            Some(checkpoint_bundle(
                checkpoint_height,
                execution_block_hash.as_str(),
                execution_state_root.as_str(),
            )),
        )
        .expect("build first ready checkpoint head")
        .expect("checkpoint message");
    let fetch_protocols = Arc::new(Mutex::new(Vec::new()));
    let network: Arc<
        dyn oasis7_proto::distributed_net::DistributedNetwork<WorldError> + Send + Sync,
    > = Arc::new(FirstReadyHeadCheckpointNetwork {
        inner: Arc::new(TestInMemoryNetwork::default()),
        fetch_protocols: Arc::clone(&fetch_protocols),
    });
    register_replication_fetch_handlers(
        &NodeReplicationNetworkHandle::new(Arc::clone(&network)),
        &replication_config_a,
        world_id,
        &config_a.network_policy,
    )
    .expect("register ready provider checkpoint handlers");
    let handle_b = NodeReplicationNetworkHandle::new(Arc::clone(&network));
    let mut endpoint_b =
        ReplicationNetworkEndpoint::new(&handle_b, world_id, true, &config_b.network_policy)
            .expect("fresh observer endpoint");
    let mut replication_b =
        ReplicationRuntime::new(config_b.replication.as_ref().expect("repl b"), "node-b")
            .expect("fresh observer runtime");
    let mut engine_b = PosNodeEngine::new(&config_b).expect("fresh observer engine");
    let mut execution_hook = CheckpointInstallingExecutionHook {
        installed: Vec::new(),
    };
    assert_eq!(
        engine_b.committed_height, 0,
        "fresh observer starts at height zero"
    );
    assert_eq!(engine_b.replication_persisted_height, 0);
    endpoint_b
        .publish_replication(&checkpoint_message)
        .expect("publish first ready checkpoint head");
    engine_b
        .tick(
            "node-b",
            world_id,
            6_000,
            None,
            Some(&mut replication_b),
            Some(&mut endpoint_b),
            None,
            Vec::new(),
            Some(&mut execution_hook),
        )
        .expect("first ready head should trigger checkpoint discovery and fetch");
    assert_eq!(
        engine_b.network_committed_height, checkpoint_height,
        "the fresh observer must first record the ready network head"
    );
    assert_eq!(execution_hook.installed, vec![checkpoint_height]);
    assert_eq!(engine_b.committed_height, checkpoint_height);
    assert_eq!(engine_b.replication_persisted_height, checkpoint_height);
    assert_eq!(engine_b.last_execution_height, checkpoint_height);
    let fetch_protocols = fetch_protocols
        .lock()
        .expect("lock observed checkpoint fetch protocols")
        .clone();
    assert!(
        fetch_protocols
            .iter()
            .any(|protocol| protocol == REPLICATION_FETCH_COMMIT_PROTOCOL),
        "ready connected provider path must fetch the checkpoint descriptor: {fetch_protocols:?}"
    );
    assert!(
        fetch_protocols
            .iter()
            .any(|protocol| protocol == REPLICATION_FETCH_BLOB_PROTOCOL),
        "ready connected provider path must fetch the checkpoint closure: {fetch_protocols:?}"
    );
    assert!(
        replication_b
            .load_commit_message_by_height(world_id, 1)
            .expect("inspect absent low history")
            .is_none(),
        "checkpoint discovery must not require a locally replayable height-one commit"
    );
    let _ = fs::remove_dir_all(&dir_a);
    let _ = fs::remove_dir_all(&dir_b);
}

#[test]
fn checkpoint_receipt_keeps_connected_provider_provenance_without_reinstall_loop() {
    let _nonce_lock = lock_checkpoint_probe_nonce();
    let _probe_nonce = CheckpointProbeNonceGuard::install();
    let world_id = "world-checkpoint-connected-candidate-receipt";
    let dir_a = temp_dir("checkpoint-connected-candidate-receipt-a");
    let dir_b = temp_dir("checkpoint-connected-candidate-receipt-b");
    let (_, public_key_a) = deterministic_keypair_hex(186);
    let (_, public_key_b) = deterministic_keypair_hex(187);
    let pos_config = signed_pos_config_with_signer_seeds(
        vec![PosValidator {
            validator_id: "node-a".to_string(),
            stake: 100,
        }],
        &[("node-a", 186)],
    );
    let replication_config_a = signed_replication_config(dir_a.clone(), 186)
        .with_remote_writer_allowlist(vec![public_key_b.clone()])
        .expect("allowlist a")
        .with_fetch_requester_allowlist(vec![public_key_b])
        .expect("fetch allowlist a");
    let replication_config_b = signed_replication_config(dir_b.clone(), 187)
        .with_remote_writer_allowlist(vec![public_key_a.clone()])
        .expect("allowlist b")
        .with_fetch_requester_allowlist(vec![public_key_a])
        .expect("fetch allowlist b");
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
    let checkpoint_height = 3;
    let execution_block_hash = format!("exec-block-{checkpoint_height}");
    let execution_state_root = format!("exec-state-{checkpoint_height}");
    let mut replication_a =
        ReplicationRuntime::new(config_a.replication.as_ref().expect("repl a"), "node-a")
            .expect("runtime a");
    let checkpoint_message = replication_a
        .build_local_commit_message_with_checkpoint(
            "node-a",
            world_id,
            6_100,
            &committed_decision(checkpoint_height),
            Some(execution_block_hash.as_str()),
            Some(execution_state_root.as_str()),
            Some(checkpoint_bundle(
                checkpoint_height,
                execution_block_hash.as_str(),
                execution_state_root.as_str(),
            )),
        )
        .expect("build checkpoint message")
        .expect("checkpoint message");
    let checkpoint_payload = super::replication_state_reconcile::parse_replication_commit_payload(
        checkpoint_message.payload.as_slice(),
    )
    .expect("decode checkpoint payload");
    let checkpoint_descriptor = checkpoint_payload
        .execution_checkpoint
        .expect("checkpoint descriptor");
    let fetch_protocols = Arc::new(Mutex::new(Vec::new()));
    let network: Arc<
        dyn oasis7_proto::distributed_net::DistributedNetwork<WorldError> + Send + Sync,
    > = Arc::new(FirstReadyHeadCheckpointNetwork {
        inner: Arc::new(TestInMemoryNetwork::default()),
        fetch_protocols: Arc::clone(&fetch_protocols),
    });
    register_replication_fetch_handlers(
        &NodeReplicationNetworkHandle::new(Arc::clone(&network)),
        &replication_config_a,
        world_id,
        &config_a.network_policy,
    )
    .expect("register checkpoint fetch handlers");
    let dht = Arc::new(TestReplicaMaintenanceDht::new(
        "node-a-provider",
        "node-b-provider",
    ));
    dht.seed_provider(
        checkpoint_descriptor.manifest_ref.as_str(),
        "node-a-provider",
    );
    for blob in &checkpoint_descriptor.blobs {
        dht.seed_provider(blob.content_hash.as_str(), "node-a-provider");
    }
    let handle_b = NodeReplicationNetworkHandle::new(Arc::clone(&network))
        .with_dht(dht)
        .with_local_provider_id("node-b-provider");
    let endpoint_b =
        ReplicationNetworkEndpoint::new(&handle_b, world_id, false, &config_b.network_policy)
            .expect("fresh observer endpoint");
    let mut replication_b =
        ReplicationRuntime::new(config_b.replication.as_ref().expect("repl b"), "node-b")
            .expect("fresh observer runtime");
    let mut engine_b = PosNodeEngine::new(&config_b).expect("fresh observer engine");
    engine_b.network_committed_height = checkpoint_height;
    let mut execution_hook = CheckpointInstallingExecutionHook {
        installed: Vec::new(),
    };

    engine_b
        .sync_missing_replication_commits(
            &endpoint_b,
            "node-b",
            world_id,
            Some(&mut replication_b),
            Some(&mut execution_hook),
        )
        .expect("connected checkpoint fetch must persist its receipt");

    let receipt_path = dir_b
        .join("checkpoint-verification")
        .join(format!("{checkpoint_height}.json"));
    let receipt: serde_json::Value = serde_json::from_slice(
        fs::read(&receipt_path)
            .expect("read checkpoint verification receipt")
            .as_slice(),
    )
    .expect("decode checkpoint verification receipt");
    assert_eq!(execution_hook.installed, vec![checkpoint_height]);
    assert!(
        receipt["fetch_observations"]
            .as_array()
            .expect("receipt observations")
            .iter()
            .all(|observation| {
                observation["connected_candidate_ids"]
                    .as_array()
                    .is_some_and(|candidates| {
                        candidates
                            .iter()
                            .any(|candidate| candidate.as_str() == Some("node-a-provider"))
                    })
            }),
        "every signed network fetch must retain its connected provider candidate: {receipt}"
    );
    assert!(
        receipt["fetch_observations"]
            .as_array()
            .expect("receipt observations")
            .iter()
            .zip(
                receipt["objects"]
                    .as_array()
                    .expect("receipt closure objects")
            )
            .all(|(observation, object)| {
                observation["source"].as_str() == Some("network_fetch")
                    && observation["signed_request"].as_bool() == Some(true)
                    && observation["response_found"].as_bool() == Some(true)
                    && observation["content_hash"] == object["expected_content_hash"]
                    && observation["observed_content_hash"] == object["observed_content_hash"]
                    && observation["observed_size_bytes"] == object["observed_size_bytes"]
            }),
        "receipt observations must bind every fetched closure object to its signed response: {receipt}"
    );

    engine_b
        .sync_missing_replication_commits(
            &endpoint_b,
            "node-b",
            world_id,
            Some(&mut replication_b),
            Some(&mut execution_hook),
        )
        .expect("receipt-backed checkpoint must not reinstall on the next sync");
    assert_eq!(
        execution_hook.installed,
        vec![checkpoint_height],
        "a successful receipt must stop repeated checkpoint installs"
    );
    assert!(
        fetch_protocols
            .lock()
            .expect("lock fetch protocols")
            .iter()
            .any(|protocol| protocol == REPLICATION_FETCH_BLOB_PROTOCOL),
        "receipt must be based on fetched checkpoint closure"
    );
    let _ = fs::remove_dir_all(&dir_a);
    let _ = fs::remove_dir_all(&dir_b);
}

#[path = "tests_storage_replication_first_ready_checkpoint_boundary_and_recovery.rs"]
mod boundary_and_recovery_tests;
