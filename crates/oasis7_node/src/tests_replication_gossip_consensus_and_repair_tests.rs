use super::*;

#[test]
fn runtime_storage_validator_core_publishes_consensus_heads() {
    let validators = vec![
        PosValidator {
            validator_id: "node-a".to_string(),
            stake: 60,
        },
        PosValidator {
            validator_id: "node-b".to_string(),
            stake: 40,
        },
    ];
    let network: Arc<
        dyn oasis7_proto::distributed_net::DistributedNetwork<WorldError> + Send + Sync,
    > = Arc::new(TestInMemoryNetwork::default());

    let config_a = NodeConfig::new("node-a", "world-storage-validator", NodeRole::Sequencer)
        .expect("config a")
        .with_tick_interval(Duration::from_millis(10))
        .expect("tick a")
        .with_pos_validators(validators.clone())
        .expect("validators a")
        .with_auto_attest_all_validators(true);
    let config_b = NodeConfig::new("node-b", "world-storage-validator", NodeRole::Storage)
        .expect("config b")
        .with_tick_interval(Duration::from_millis(10))
        .expect("tick b")
        .with_pos_validators(validators)
        .expect("validators b")
        .with_network_policy(NodeNetworkPolicy {
            deployment_mode: oasis7_proto::distributed_dht::PeerDeploymentMode::Private,
            node_role_claim: oasis7_proto::distributed_dht::PeerNodeRole::ValidatorCore,
        })
        .expect("storage validator-core policy")
        .with_auto_attest_all_validators(true);

    let mut runtime_a = with_noop_execution_hook(NodeRuntime::new(config_a))
        .with_replication_network(NodeReplicationNetworkHandle::new(Arc::clone(&network)));
    let mut runtime_b = with_noop_execution_hook(NodeRuntime::new(config_b))
        .with_replication_network(NodeReplicationNetworkHandle::new(Arc::clone(&network)));
    runtime_a.start().expect("start a");
    runtime_b.start().expect("start b");
    let synced = wait_until(Instant::now() + Duration::from_secs(8), || {
        let snapshot_a = runtime_a.snapshot();
        let snapshot_b = runtime_b.snapshot();
        snapshot_a.consensus.known_peer_heads >= 1 && snapshot_b.consensus.known_peer_heads >= 1
    });

    let snapshot_a = runtime_a.snapshot();
    let snapshot_b = runtime_b.snapshot();
    assert!(
        synced,
        "storage validator-core consensus heads did not converge: a_known={} a_heads={:?} b_known={} b_heads={:?} a_last_error={:?} b_last_error={:?}",
        snapshot_a.consensus.known_peer_heads,
        snapshot_a.consensus.peer_heads,
        snapshot_b.consensus.known_peer_heads,
        snapshot_b.consensus.peer_heads,
        snapshot_a.last_error,
        snapshot_b.last_error
    );

    runtime_a.stop().expect("stop a");
    runtime_b.stop().expect("stop b");
}

#[test]
fn runtime_storage_validator_core_rebroadcasts_replicated_commit_heads() {
    let dir_a = temp_dir("storage-validator-rebroadcast-a");
    let dir_b = temp_dir("storage-validator-rebroadcast-b");
    let validators = vec![
        PosValidator {
            validator_id: "node-a".to_string(),
            stake: 60,
        },
        PosValidator {
            validator_id: "node-b".to_string(),
            stake: 40,
        },
    ];
    let pos_config =
        signed_pos_config_with_signer_seeds(validators, &[("node-a", 81), ("node-b", 82)]);
    let network: Arc<
        dyn oasis7_proto::distributed_net::DistributedNetwork<WorldError> + Send + Sync,
    > = Arc::new(TestInMemoryNetwork::default());

    let config_a = NodeConfig::new(
        "node-a",
        "world-storage-validator-rebroadcast",
        NodeRole::Sequencer,
    )
    .expect("config a")
    .with_tick_interval(Duration::from_millis(10))
    .expect("tick a")
    .with_pos_config(pos_config.clone())
    .expect("pos config a")
    .with_auto_attest_all_validators(true)
    .with_replication(signed_replication_config(dir_a.clone(), 81));
    let config_b = NodeConfig::new(
        "node-b",
        "world-storage-validator-rebroadcast",
        NodeRole::Storage,
    )
    .expect("config b")
    .with_tick_interval(Duration::from_millis(10))
    .expect("tick b")
    .with_pos_config(pos_config)
    .expect("pos config b")
    .with_network_policy(NodeNetworkPolicy {
        deployment_mode: oasis7_proto::distributed_dht::PeerDeploymentMode::Private,
        node_role_claim: oasis7_proto::distributed_dht::PeerNodeRole::ValidatorCore,
    })
    .expect("storage validator-core policy")
    .with_auto_attest_all_validators(true)
    .with_replication(signed_replication_config(dir_b.clone(), 82));

    let mut runtime_a = with_noop_execution_hook(NodeRuntime::new(config_a))
        .with_replication_network(NodeReplicationNetworkHandle::new(Arc::clone(&network)));
    let mut runtime_b = with_noop_execution_hook(NodeRuntime::new(config_b))
        .with_replication_network(NodeReplicationNetworkHandle::new(Arc::clone(&network)));
    runtime_a.start().expect("start a");
    runtime_b.start().expect("start b");

    let synced = wait_until(Instant::now() + Duration::from_secs(8), || {
        let snapshot_a = runtime_a.snapshot();
        let snapshot_b = runtime_b.snapshot();
        snapshot_a
            .consensus
            .peer_heads
            .iter()
            .any(|head| head.node_id == "node-b")
            && snapshot_b.consensus.replication_persisted_height
                >= snapshot_a.consensus.committed_height
    });
    let snapshot_a = runtime_a.snapshot();
    let snapshot_b = runtime_b.snapshot();

    runtime_a.stop().expect("stop a");
    runtime_b.stop().expect("stop b");

    assert!(
        synced,
        "storage validator-core did not rebroadcast replicated heads: a_committed={} a_known={} a_heads={:?} a_last_error={:?} b_committed={} b_repl={} b_known={} b_heads={:?} b_last_error={:?}",
        snapshot_a.consensus.committed_height,
        snapshot_a.consensus.known_peer_heads,
        snapshot_a.consensus.peer_heads,
        snapshot_a.last_error,
        snapshot_b.consensus.committed_height,
        snapshot_b.consensus.replication_persisted_height,
        snapshot_b.consensus.known_peer_heads,
        snapshot_b.consensus.peer_heads,
        snapshot_b.last_error
    );

    let _ = fs::remove_dir_all(&dir_a);
    let _ = fs::remove_dir_all(&dir_b);
}

#[test]
fn runtime_network_consensus_rebroadcasts_pending_proposal_to_late_joiner() {
    let validators = vec![
        PosValidator {
            validator_id: "node-a".to_string(),
            stake: 60,
        },
        PosValidator {
            validator_id: "node-b".to_string(),
            stake: 40,
        },
    ];
    let network: Arc<
        dyn oasis7_proto::distributed_net::DistributedNetwork<WorldError> + Send + Sync,
    > = Arc::new(TestInMemoryNetwork::default());
    let mut pos_config = NodePosConfig::ethereum_like(validators.clone());
    pos_config.slot_clock_genesis_unix_ms = Some(0);

    let config_a = NodeConfig::new("node-a", "world-network-late-join", NodeRole::Sequencer)
        .expect("config a")
        .with_tick_interval(Duration::from_millis(10))
        .expect("tick a")
        .with_pos_config(pos_config.clone())
        .expect("pos config a");
    let config_b = NodeConfig::new("node-b", "world-network-late-join", NodeRole::Observer)
        .expect("config b")
        .with_tick_interval(Duration::from_millis(10))
        .expect("tick b")
        .with_pos_config(pos_config)
        .expect("pos config b")
        .with_allow_local_proposals(false);

    let mut runtime_a = with_noop_execution_hook(NodeRuntime::new(config_a))
        .with_replication_network(NodeReplicationNetworkHandle::new(Arc::clone(&network)));
    runtime_a.start().expect("start a");
    let proposer_stalled = wait_until(Instant::now() + Duration::from_secs(2), || {
        let snapshot = runtime_a.snapshot();
        snapshot.consensus.committed_height == 0
            && snapshot
                .consensus
                .pending_proposal
                .as_ref()
                .map(|proposal| proposal.height == 1 && proposal.proposer_id == "node-a")
                .unwrap_or(false)
    });
    assert!(
        proposer_stalled,
        "single-node proposer did not open pending proposal before late join: {:?}",
        runtime_a.snapshot()
    );

    let mut runtime_b = NodeRuntime::new(config_b)
        .with_replication_network(NodeReplicationNetworkHandle::new(Arc::clone(&network)));
    runtime_b.start().expect("start b");

    let late_joiner_committed = wait_until(Instant::now() + Duration::from_secs(6), || {
        runtime_b.snapshot().consensus.committed_height >= 1
    });

    let snapshot_a = runtime_a.snapshot();
    let snapshot_b = runtime_b.snapshot();
    assert!(
        late_joiner_committed,
        "late joiner did not learn rebroadcast proposal: a_committed={} a_pending={:?} a_last_error={:?} b_committed={} b_pending={:?} b_last_error={:?}",
        snapshot_a.consensus.committed_height,
        snapshot_a.consensus.pending_proposal,
        snapshot_a.last_error,
        snapshot_b.consensus.committed_height,
        snapshot_b.consensus.pending_proposal,
        snapshot_b.last_error
    );

    runtime_a.stop().expect("stop a");
    runtime_b.stop().expect("stop b");
}

#[test]
fn runtime_gossip_replication_syncs_distfs_commit_files() {
    let socket_a = UdpSocket::bind("127.0.0.1:0").expect("bind a");
    let socket_b = UdpSocket::bind("127.0.0.1:0").expect("bind b");
    let addr_a = socket_a.local_addr().expect("addr a");
    let addr_b = socket_b.local_addr().expect("addr b");
    drop(socket_a);
    drop(socket_b);

    let dir_a = temp_dir("replication-a");
    let dir_b = temp_dir("replication-b");
    let validators = vec![PosValidator {
        validator_id: "node-a".to_string(),
        stake: 100,
    }];

    let config_a = NodeConfig::new("node-a", "world-repl", NodeRole::Sequencer)
        .expect("config a")
        .with_tick_interval(Duration::from_millis(10))
        .expect("tick a")
        .with_pos_validators(validators.clone())
        .expect("validators a")
        .with_auto_attest_all_validators(true)
        .with_gossip_optional(addr_a, vec![addr_b])
        .with_replication_root(dir_a.clone())
        .expect("replication a");
    let config_b = NodeConfig::new("node-b", "world-repl", NodeRole::Observer)
        .expect("config b")
        .with_tick_interval(Duration::from_millis(10))
        .expect("tick b")
        .with_pos_validators(validators)
        .expect("validators b")
        .with_auto_attest_all_validators(true)
        .with_gossip_optional(addr_b, vec![addr_a])
        .with_replication_root(dir_b.clone())
        .expect("replication b");

    let mut runtime_a = with_noop_execution_hook(NodeRuntime::new(config_a));
    let mut runtime_b = NodeRuntime::new(config_b);
    runtime_b.start().expect("start b");
    let observer_ready = wait_until(Instant::now() + Duration::from_secs(2), || {
        let snapshot = runtime_b.snapshot();
        snapshot.tick_count > 0 && snapshot.last_error.is_none()
    });
    assert!(
        observer_ready,
        "observer runtime did not start draining gossip before sequencer start: {:?}",
        runtime_b.snapshot()
    );
    runtime_a.start().expect("start a");

    let store_b = LocalCasStore::new(dir_b.join("store"));
    let replicated = wait_until(Instant::now() + Duration::from_secs(8), || {
        store_b
            .list_files()
            .map(|files| {
                files
                    .iter()
                    .any(|item| item.path.starts_with("consensus/commits/"))
                    && dir_b.join("replication_remote_guards.json").exists()
            })
            .unwrap_or(false)
    });
    let files = store_b.list_files().expect("list files");
    let snapshot_a = runtime_a.snapshot();
    let snapshot_b = runtime_b.snapshot();

    runtime_a.stop().expect("stop a");
    runtime_b.stop().expect("stop b");

    assert!(
        replicated,
        "expected gossip replication to apply commit files and guard, got files={files:?}, a_committed={}, a_network_committed={}, a_known_peer_heads={}, a_last_error={:?}, b_committed={}, b_network_committed={}, b_known_peer_heads={}, b_last_error={:?}",
        snapshot_a.consensus.committed_height,
        snapshot_a.consensus.network_committed_height,
        snapshot_a.consensus.known_peer_heads,
        snapshot_a.last_error,
        snapshot_b.consensus.committed_height,
        snapshot_b.consensus.network_committed_height,
        snapshot_b.consensus.known_peer_heads,
        snapshot_b.last_error
    );
    assert!(
        files
            .iter()
            .any(|item| item.path.starts_with("consensus/commits/"))
    );
    assert!(dir_b.join("replication_remote_guards.json").exists());

    let _ = fs::remove_dir_all(&dir_a);
    let _ = fs::remove_dir_all(&dir_b);
}

#[test]
fn runtime_network_replication_syncs_distfs_commit_files() {
    let dir_a = temp_dir("network-repl-a");
    let dir_b = temp_dir("network-repl-b");
    let validators = vec![
        PosValidator {
            validator_id: "node-a".to_string(),
            stake: 60,
        },
        PosValidator {
            validator_id: "node-b".to_string(),
            stake: 40,
        },
    ];
    let pos_config =
        signed_pos_config_with_signer_seeds(validators, &[("node-a", 71), ("node-b", 72)]);
    let network: Arc<
        dyn oasis7_proto::distributed_net::DistributedNetwork<WorldError> + Send + Sync,
    > = Arc::new(TestInMemoryNetwork::default());

    let config_a = NodeConfig::new("node-a", "world-network-repl", NodeRole::Sequencer)
        .expect("config a")
        .with_tick_interval(Duration::from_millis(10))
        .expect("tick a")
        .with_pos_config(pos_config.clone())
        .expect("pos config a")
        .with_auto_attest_all_validators(true)
        .with_replication(signed_replication_config(dir_a.clone(), 71));
    let config_b = NodeConfig::new("node-b", "world-network-repl", NodeRole::Observer)
        .expect("config b")
        .with_tick_interval(Duration::from_millis(10))
        .expect("tick b")
        .with_pos_config(pos_config)
        .expect("pos config b")
        .with_replication(signed_replication_config(dir_b.clone(), 72));

    let mut runtime_a = with_noop_execution_hook(NodeRuntime::new(config_a))
        .with_replication_network(NodeReplicationNetworkHandle::new(Arc::clone(&network)));
    let mut runtime_b = NodeRuntime::new(config_b)
        .with_replication_network(NodeReplicationNetworkHandle::new(Arc::clone(&network)));
    runtime_a.start().expect("start a");
    runtime_b.start().expect("start b");

    let store_b = LocalCasStore::new(dir_b.join("store"));
    let replicated = wait_until(Instant::now() + Duration::from_secs(3), || {
        store_b
            .list_files()
            .map(|files| {
                files
                    .iter()
                    .any(|item| item.path.starts_with("consensus/commits/"))
            })
            .unwrap_or(false)
    });
    let files = store_b.list_files().expect("list files");

    runtime_a.stop().expect("stop a");
    runtime_b.stop().expect("stop b");

    assert!(
        replicated,
        "expected network replication to apply commit files, got files={files:?}"
    );
    assert!(
        files
            .iter()
            .any(|item| item.path.starts_with("consensus/commits/"))
    );

    let _ = fs::remove_dir_all(&dir_a);
    let _ = fs::remove_dir_all(&dir_b);
}

#[test]
fn runtime_network_replication_tracks_peer_heads_between_validator_sequencers() {
    let dir_a = temp_dir("network-repl-validator-a");
    let dir_b = temp_dir("network-repl-validator-b");
    let validators = vec![
        PosValidator {
            validator_id: "node-a".to_string(),
            stake: 60,
        },
        PosValidator {
            validator_id: "node-b".to_string(),
            stake: 40,
        },
    ];
    let pos_config =
        signed_pos_config_with_signer_seeds(validators, &[("node-a", 73), ("node-b", 74)]);
    let network: Arc<
        dyn oasis7_proto::distributed_net::DistributedNetwork<WorldError> + Send + Sync,
    > = Arc::new(TestInMemoryNetwork::default());

    let config_a = NodeConfig::new(
        "node-a",
        "world-network-repl-validator",
        NodeRole::Sequencer,
    )
    .expect("config a")
    .with_tick_interval(Duration::from_millis(10))
    .expect("tick a")
    .with_pos_config(pos_config.clone())
    .expect("pos config a")
    .with_auto_attest_all_validators(true)
    .with_replication(signed_replication_config(dir_a.clone(), 73));
    let config_b = NodeConfig::new(
        "node-b",
        "world-network-repl-validator",
        NodeRole::Sequencer,
    )
    .expect("config b")
    .with_tick_interval(Duration::from_millis(10))
    .expect("tick b")
    .with_pos_config(pos_config)
    .expect("pos config b")
    .with_auto_attest_all_validators(true)
    .with_replication(signed_replication_config(dir_b.clone(), 74));

    let mut runtime_a = with_noop_execution_hook(NodeRuntime::new(config_a))
        .with_replication_network(NodeReplicationNetworkHandle::new(Arc::clone(&network)))
        .with_replication_network_consensus_enabled(false);
    let mut runtime_b = with_noop_execution_hook(NodeRuntime::new(config_b))
        .with_replication_network(NodeReplicationNetworkHandle::new(Arc::clone(&network)))
        .with_replication_network_consensus_enabled(false);
    runtime_a.start().expect("start a");
    runtime_b.start().expect("start b");

    let synced = wait_until(Instant::now() + Duration::from_secs(8), || {
        let snapshot_a = runtime_a.snapshot();
        let snapshot_b = runtime_b.snapshot();
        snapshot_a.consensus.known_peer_heads >= 1 && snapshot_b.consensus.known_peer_heads >= 1
    });
    let snapshot_a = runtime_a.snapshot();
    let snapshot_b = runtime_b.snapshot();

    runtime_a.stop().expect("stop a");
    runtime_b.stop().expect("stop b");

    assert!(
        synced,
        "validator sequencers did not observe replication peer heads without consensus network: a_committed={} a_known={} a_heads={:?} a_last_error={:?} b_committed={} b_known={} b_heads={:?} b_last_error={:?}",
        snapshot_a.consensus.committed_height,
        snapshot_a.consensus.known_peer_heads,
        snapshot_a.consensus.peer_heads,
        snapshot_a.last_error,
        snapshot_b.consensus.committed_height,
        snapshot_b.consensus.known_peer_heads,
        snapshot_b.consensus.peer_heads,
        snapshot_b.last_error
    );

    let _ = fs::remove_dir_all(&dir_a);
    let _ = fs::remove_dir_all(&dir_b);
}

#[test]
fn runtime_network_replication_fetch_handlers_serve_commit_and_blob() {
    run_test_with_timeout(
        "runtime_network_replication_fetch_handlers_serve_commit_and_blob",
        Duration::from_secs(10),
        || {
            let dir_a = temp_dir("network-fetch-a");
            let validators = vec![PosValidator {
                validator_id: "node-a".to_string(),
                stake: 100,
            }];
            let pos_config = signed_pos_config_with_signer_seeds(validators, &[("node-a", 77)]);
            let network: Arc<
                dyn oasis7_proto::distributed_net::DistributedNetwork<WorldError> + Send + Sync,
            > = Arc::new(TestInMemoryNetwork::default());

            let config_a = NodeConfig::new("node-a", "world-network-fetch", NodeRole::Sequencer)
                .expect("config a")
                .with_tick_interval(Duration::from_millis(10))
                .expect("tick a")
                .with_pos_config(pos_config)
                .expect("pos config a")
                .with_auto_attest_all_validators(true)
                .with_replication(signed_replication_config(dir_a.clone(), 77));
            let mut runtime_a = with_noop_execution_hook(NodeRuntime::new(config_a))
                .with_replication_network(NodeReplicationNetworkHandle::new(Arc::clone(&network)));

            runtime_a.start().expect("start a");
            assert!(
                runtime_a.snapshot().running,
                "runtime worker must report running immediately after start"
            );
            let committed = wait_until(Instant::now() + Duration::from_secs(2), || {
                runtime_a.snapshot().consensus.committed_height >= 1
            });
            let snapshot = runtime_a.snapshot();
            assert!(
                committed,
                "runtime did not commit height 1 before fetch-handler check: committed={} persisted={} tick_count={} running={} last_tick_unix_ms={:?} last_error={:?}",
                snapshot.consensus.committed_height,
                snapshot.consensus.replication_persisted_height,
                snapshot.tick_count,
                snapshot.running,
                snapshot.last_tick_unix_ms,
                snapshot.last_error
            );
            let target_height = snapshot.consensus.committed_height;

            let fetch_commit_request =
                signed_fetch_commit_request_for_test("world-network-fetch", target_height, 77);
            let fetch_commit_payload =
                serde_json::to_vec(&fetch_commit_request).expect("encode fetch commit request");
            let fetch_commit_response_payload = network
                .request(
                    super::super::replication::REPLICATION_FETCH_COMMIT_PROTOCOL,
                    fetch_commit_payload.as_slice(),
                )
                .expect("fetch commit response");
            let fetch_commit_response: super::super::replication::FetchCommitResponse =
                serde_json::from_slice(&fetch_commit_response_payload)
                    .expect("decode fetch commit");
            assert!(fetch_commit_response.found);
            let commit_message = fetch_commit_response.message.expect("commit message");
            assert_eq!(commit_message.world_id, "world-network-fetch");
            assert_eq!(commit_message.record.world_id, "world-network-fetch");
            assert_eq!(
                commit_message.record.path,
                format!("consensus/commits/{:020}.json", target_height)
            );

            let fetch_blob_request =
                signed_fetch_blob_request_for_test(commit_message.record.content_hash.as_str(), 77);
            let fetch_blob_payload =
                serde_json::to_vec(&fetch_blob_request).expect("encode fetch blob request");
            let fetch_blob_response_payload = network
                .request(
                    super::super::replication::REPLICATION_FETCH_BLOB_PROTOCOL,
                    fetch_blob_payload.as_slice(),
                )
                .expect("fetch blob response");
            let fetch_blob_response: super::super::replication::FetchBlobResponse =
                serde_json::from_slice(&fetch_blob_response_payload).expect("decode fetch blob");
            assert!(fetch_blob_response.found);
            assert_eq!(
                fetch_blob_response.blob.expect("blob payload"),
                commit_message.payload
            );

            runtime_a.stop().expect("stop a");
            let _ = fs::remove_dir_all(&dir_a);
        },
    );
}

#[test]
fn single_validator_in_memory_replication_fetch_commits_height_one_on_first_tick() {
    let dir_a = temp_dir("network-fetch-first-tick-a");
    let validators = vec![PosValidator {
        validator_id: "node-a".to_string(),
        stake: 100,
    }];
    let pos_config = signed_pos_config_with_signer_seeds(validators, &[("node-a", 77)]);
    let network: Arc<
        dyn oasis7_proto::distributed_net::DistributedNetwork<WorldError> + Send + Sync,
    > = Arc::new(TestInMemoryNetwork::default());

    let config_a = NodeConfig::new("node-a", "world-network-fetch", NodeRole::Sequencer)
        .expect("config a")
        .with_tick_interval(Duration::from_millis(10))
        .expect("tick a")
        .with_pos_config(pos_config)
        .expect("pos config a")
        .with_auto_attest_all_validators(true)
        .with_replication(signed_replication_config(dir_a.clone(), 77));

    let validator_signer_public_keys = config_a
        .pos_config
        .validator_signer_public_keys
        .values()
        .cloned()
        .collect::<Vec<_>>();
    let effective_replication = config_a
        .replication
        .as_ref()
        .expect("replication config a")
        .clone()
        .with_default_remote_writer_allowlist(validator_signer_public_keys.iter().cloned())
        .expect("writer allowlist")
        .with_default_fetch_requester_allowlist(validator_signer_public_keys)
        .expect("fetch allowlist");

    let handle_a = NodeReplicationNetworkHandle::new(Arc::clone(&network));
    register_replication_fetch_handlers(
        &handle_a,
        &effective_replication,
        "world-network-fetch",
        &config_a.network_policy,
    )
    .expect("register fetch handlers");

    let mut engine = PosNodeEngine::new(&config_a).expect("engine a");
    let mut replication =
        ReplicationRuntime::new(&effective_replication, "node-a").expect("replication runtime a");
    let mut endpoint = ReplicationNetworkEndpoint::new(
        &handle_a,
        "world-network-fetch",
        true,
        &config_a.network_policy,
    )
    .expect("replication endpoint a");
    let calls: Arc<Mutex<Vec<NodeExecutionCommitContext>>> = Arc::new(Mutex::new(Vec::new()));
    let mut hook = RecordingExecutionHook::new(calls);

    let tick = engine
        .tick(
            "node-a",
            "world-network-fetch",
            1_000,
            None,
            Some(&mut replication),
            Some(&mut endpoint),
            None,
            Vec::new(),
            Some(&mut hook),
        )
        .expect("first tick commits height 1");
    assert_eq!(tick.consensus_snapshot.committed_height, 1);
    assert_eq!(tick.consensus_snapshot.replication_persisted_height, 1);

    let fetch_commit_request = signed_fetch_commit_request_for_test("world-network-fetch", 1, 77);
    let fetch_commit_payload =
        serde_json::to_vec(&fetch_commit_request).expect("encode fetch commit request");
    let fetch_commit_response_payload = network
        .request(
            super::super::replication::REPLICATION_FETCH_COMMIT_PROTOCOL,
            fetch_commit_payload.as_slice(),
        )
        .expect("fetch commit response");
    let fetch_commit_response: super::super::replication::FetchCommitResponse =
        serde_json::from_slice(&fetch_commit_response_payload).expect("decode fetch commit");
    assert!(fetch_commit_response.found);
    let commit_message = fetch_commit_response.message.expect("commit message");
    assert_eq!(commit_message.world_id, "world-network-fetch");

    let fetch_blob_request =
        signed_fetch_blob_request_for_test(commit_message.record.content_hash.as_str(), 77);
    let fetch_blob_payload =
        serde_json::to_vec(&fetch_blob_request).expect("encode fetch blob request");
    let fetch_blob_response_payload = network
        .request(
            super::super::replication::REPLICATION_FETCH_BLOB_PROTOCOL,
            fetch_blob_payload.as_slice(),
        )
        .expect("fetch blob response");
    let fetch_blob_response: super::super::replication::FetchBlobResponse =
        serde_json::from_slice(&fetch_blob_response_payload).expect("decode fetch blob");
    assert!(fetch_blob_response.found);
    assert_eq!(
        fetch_blob_response.blob.expect("blob payload"),
        commit_message.payload
    );

    let _ = fs::remove_dir_all(&dir_a);
}
