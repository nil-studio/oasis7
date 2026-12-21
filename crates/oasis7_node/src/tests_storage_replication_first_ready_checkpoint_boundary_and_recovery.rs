use super::*;

#[test]
fn checkpoint_receipt_recovers_finalization_failure_without_reinstalling_generic_connected_closure()
{
    let _nonce_lock = lock_checkpoint_probe_nonce();
    let _probe_nonce = CheckpointProbeNonceGuard::install();
    let world_id = "world-checkpoint-generic-connected-candidate";
    let dir_a = temp_dir("checkpoint-generic-connected-candidate-a");
    let dir_b = temp_dir("checkpoint-generic-connected-candidate-b");
    let (_, public_key_a) = deterministic_keypair_hex(188);
    let (_, public_key_b) = deterministic_keypair_hex(189);
    let pos_config = signed_pos_config_with_signer_seeds(
        vec![PosValidator {
            validator_id: "node-a".to_string(),
            stake: 100,
        }],
        &[("node-a", 188)],
    );
    let replication_config_a = signed_replication_config(dir_a.clone(), 188)
        .with_remote_writer_allowlist(vec![public_key_b.clone()])
        .expect("allowlist a")
        .with_fetch_requester_allowlist(vec![public_key_b])
        .expect("fetch allowlist a");
    let replication_config_b = signed_replication_config(dir_b.clone(), 189)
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
    let checkpoint_height = 4;
    let execution_block_hash = format!("exec-block-{checkpoint_height}");
    let execution_state_root = format!("exec-state-{checkpoint_height}");
    let mut replication_a =
        ReplicationRuntime::new(config_a.replication.as_ref().expect("repl a"), "node-a")
            .expect("runtime a");
    let checkpoint_message = replication_a
        .build_local_commit_message_with_checkpoint(
            "node-a",
            world_id,
            6_200,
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
    let checkpoint_descriptor =
        super::super::replication_state_reconcile::parse_replication_commit_payload(
            checkpoint_message.payload.as_slice(),
        )
        .expect("decode checkpoint payload")
        .execution_checkpoint
        .expect("checkpoint descriptor");
    let network: Arc<
        dyn oasis7_proto::distributed_net::DistributedNetwork<WorldError> + Send + Sync,
    > = Arc::new(FirstReadyHeadCheckpointNetwork {
        inner: Arc::new(TestInMemoryNetwork::default()),
        fetch_protocols: Arc::new(Mutex::new(Vec::new())),
    });
    register_replication_fetch_handlers(
        &NodeReplicationNetworkHandle::new(Arc::clone(&network)),
        &replication_config_a,
        world_id,
        &config_a.network_policy,
    )
    .expect("register checkpoint fetch handlers");
    // The generic connected route succeeds even before a DHT provider record is visible.
    let handle_b = NodeReplicationNetworkHandle::new(Arc::clone(&network))
        .with_dht(Arc::new(TestReplicaMaintenanceDht::new(
            "unused-provider",
            "node-b",
        )))
        .with_local_provider_id("node-b");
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
    let receipt_path = dir_b
        .join("checkpoint-verification")
        .join(format!("{checkpoint_height}.json"));
    // A directory at the publication path deterministically makes the
    // no-overwrite hard-link finalization fail after the closure is installed.
    fs::create_dir_all(&receipt_path).expect("block initial receipt publication");

    let first_sync = engine_b
        .sync_missing_replication_commits(
            &endpoint_b,
            "node-b",
            world_id,
            Some(&mut replication_b),
            Some(&mut execution_hook),
        )
        .expect_err("initial receipt finalization must fail after checkpoint installation");
    assert!(
        first_sync
            .to_string()
            .contains("publish checkpoint verification receipt"),
        "expected receipt publication failure, got: {first_sync}"
    );
    assert_eq!(
        engine_b.last_execution_height, checkpoint_height,
        "the failed finalization must retain the installed checkpoint identity for retry"
    );
    fs::remove_dir(&receipt_path).expect("unblock receipt publication for retry");
    engine_b
        .sync_missing_replication_commits(
            &endpoint_b,
            "node-b",
            world_id,
            Some(&mut replication_b),
            Some(&mut execution_hook),
        )
        .expect("retry must finalize the receipt without reinstalling the closure");

    assert_eq!(
        execution_hook.installed,
        vec![checkpoint_height],
        "an installed checkpoint must not be installed again while provenance receipt finalization is pending"
    );
    let receipt: serde_json::Value = serde_json::from_slice(
        fs::read(&receipt_path)
            .expect("read checkpoint verification receipt")
            .as_slice(),
    )
    .expect("decode checkpoint verification receipt");
    assert!(
        receipt["fetch_observations"]
            .as_array()
            .expect("receipt observations")
            .iter()
            .all(|observation| {
                observation["source"].as_str() == Some("network_fetch")
                    && observation["signed_request"].as_bool() == Some(true)
                    && observation["connected_candidate_ids"]
                        .as_array()
                        .is_some_and(|candidates| {
                            candidates.iter().any(|id| id.as_str() == Some("node-a"))
                        })
            }),
        "generic fetches must retain the actual connected candidate, not only a DHT provider hint: {receipt}"
    );
    assert_eq!(
        receipt["objects"]
            .as_array()
            .expect("receipt objects")
            .len(),
        checkpoint_descriptor.blobs.len() + 1,
        "receipt must bind the manifest and every checkpoint blob"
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
                observation["response_found"].as_bool() == Some(true)
                    && observation["content_hash"] == object["expected_content_hash"]
                    && observation["observed_content_hash"] == object["observed_content_hash"]
                    && observation["observed_size_bytes"] == object["observed_size_bytes"]
            }),
        "recovered runtime receipt must retain response and hash/size bindings: {receipt}"
    );
    let _ = fs::remove_dir_all(&dir_a);
    let _ = fs::remove_dir_all(&dir_b);
}

#[test]
fn fresh_observer_bootstraps_checkpoint_at_boundary_before_height_one_peer_mismatch() {
    let _nonce_lock = lock_checkpoint_probe_nonce();
    let world_id = "world-gap-sync-bootstrap-before-height-one";
    let dir_a = temp_dir("gap-sync-bootstrap-before-height-one-a");
    let dir_b = temp_dir("gap-sync-bootstrap-before-height-one-b");
    let (_, public_key_a) = deterministic_keypair_hex(184);
    let (_, public_key_b) = deterministic_keypair_hex(185);
    let pos_config = signed_pos_config_with_signer_seeds(
        vec![PosValidator {
            validator_id: "node-a".to_string(),
            stake: 100,
        }],
        &[("node-a", 184)],
    );
    let replication_config_a = signed_replication_config(dir_a.clone(), 184)
        .with_remote_writer_allowlist(vec![public_key_b.clone()])
        .expect("allowlist a")
        .with_fetch_requester_allowlist(vec![public_key_b])
        .expect("fetch allowlist a");
    let replication_config_b = signed_replication_config(dir_b.clone(), 185)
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
    let checkpoint_height = 64;
    let mut replication_a =
        ReplicationRuntime::new(config_a.replication.as_ref().expect("repl a"), "node-a")
            .expect("runtime a");
    let incremental_message = replication_a
        .build_local_commit_message(
            "node-a",
            world_id,
            5_900,
            &committed_decision(1),
            Some("exec-block-1"),
            Some("exec-state-1"),
        )
        .expect("build incompatible height-one tail")
        .expect("height-one message");
    let checkpoint_block_hash = format!("exec-block-{checkpoint_height}");
    let checkpoint_state_root = format!("exec-state-{checkpoint_height}");
    let checkpoint_message = replication_a
        .build_local_commit_message_with_checkpoint(
            "node-a",
            world_id,
            5_963,
            &committed_decision(checkpoint_height),
            Some(checkpoint_block_hash.as_str()),
            Some(checkpoint_state_root.as_str()),
            Some(checkpoint_bundle(
                checkpoint_height,
                checkpoint_block_hash.as_str(),
                checkpoint_state_root.as_str(),
            )),
        )
        .expect("build checkpoint boundary")
        .expect("checkpoint boundary message");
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
    .expect("register ready checkpoint providers");
    let handle_b = NodeReplicationNetworkHandle::new(Arc::clone(&network));
    let mut endpoint_b =
        ReplicationNetworkEndpoint::new(&handle_b, world_id, true, &config_b.network_policy)
            .expect("fresh observer endpoint");
    let mut replication_b =
        ReplicationRuntime::new(config_b.replication.as_ref().expect("repl b"), "node-b")
            .expect("fresh observer runtime");
    let mut engine_b = PosNodeEngine::new(&config_b).expect("fresh observer engine");
    assert!(
        replication_b
            .load_commit_message_by_height(world_id, checkpoint_height)
            .expect("inspect fresh observer checkpoint state")
            .is_none(),
        "fresh observer must start without a locally persisted checkpoint"
    );
    assert_eq!(engine_b.last_execution_height, 0);
    let mut execution_hook = BootstrapBeforeIncrementalHook {
        installed: Vec::new(),
        incremental_commits: Vec::new(),
        rollback_heights: Vec::new(),
    };
    endpoint_b
        .publish_replication(&incremental_message)
        .expect("publish incompatible height-one tail");
    endpoint_b
        .publish_replication(&checkpoint_message)
        .expect("publish checkpoint boundary after incremental tail");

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
        .expect("checkpoint bootstrap must precede incompatible height-one incremental replay");

    assert_eq!(engine_b.network_committed_height, checkpoint_height);
    assert_eq!(execution_hook.installed, vec![checkpoint_height]);
    assert!(
        execution_hook.incremental_commits.is_empty(),
        "fresh observer must not execute the height-one tail before checkpoint bootstrap: {:?}",
        execution_hook.incremental_commits
    );
    assert!(
        execution_hook.rollback_heights.is_empty(),
        "fresh observer must not attempt unavailable height-zero rollback: {:?}",
        execution_hook.rollback_heights
    );
    let fetch_protocols = fetch_protocols
        .lock()
        .expect("lock observed checkpoint fetch protocols")
        .clone();
    assert!(
        fetch_protocols
            .iter()
            .any(|protocol| protocol == REPLICATION_FETCH_COMMIT_PROTOCOL),
        "checkpoint bootstrap must fetch the checkpoint descriptor: {fetch_protocols:?}"
    );
    assert!(
        fetch_protocols
            .iter()
            .any(|protocol| protocol == REPLICATION_FETCH_BLOB_PROTOCOL),
        "checkpoint bootstrap must fetch the checkpoint closure: {fetch_protocols:?}"
    );
    assert_eq!(engine_b.committed_height, checkpoint_height);
    assert_eq!(engine_b.replication_persisted_height, checkpoint_height);
    assert!(
        replication_b
            .load_commit_message_by_height(world_id, 1)
            .expect("inspect height-one replication")
            .is_none(),
        "checkpoint bootstrap must not persist the incompatible height-one tail"
    );
    let _ = fs::remove_dir_all(&dir_a);
    let _ = fs::remove_dir_all(&dir_b);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InitialPeerHead {
    Unavailable,
    UnavailableWithObservedHigh,
    HighCheckpoint,
    StaleHeightOne,
}
fn peer_head_checkpoint_before_height_one_with_stale_dht(
    initial_peer_head: InitialPeerHead,
    initial_checkpoint_fetch_available: bool,
    stale_dht_height_one: bool,
    initial_checkpoint_fetch_not_found: bool,
) {
    let _nonce_lock = lock_checkpoint_probe_nonce();
    let _probe_nonce = stale_dht_height_one.then(CheckpointProbeNonceGuard::install);
    let world_id = "world-peer-head-checkpoint-before-height-one";
    let dir_a = temp_dir("peer-head-checkpoint-before-height-one-a");
    let dir_b = temp_dir("peer-head-checkpoint-before-height-one-b");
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
    let checkpoint_height = 64;
    let mut replication_a =
        ReplicationRuntime::new(config_a.replication.as_ref().expect("repl a"), "node-a")
            .expect("runtime a");
    let height_one_message = replication_a
        .build_local_commit_message(
            "node-a",
            world_id,
            6_100,
            &committed_decision(1),
            Some("peer-exec-block-1"),
            Some("peer-exec-state-1"),
        )
        .expect("build incompatible height-one message")
        .expect("height-one message");
    let checkpoint_block_hash = format!("exec-block-{checkpoint_height}");
    let checkpoint_state_root = format!("exec-state-{checkpoint_height}");
    replication_a
        .build_local_commit_message_with_checkpoint(
            "node-a",
            world_id,
            6_164,
            &committed_decision(checkpoint_height),
            Some(checkpoint_block_hash.as_str()),
            Some(checkpoint_state_root.as_str()),
            Some(checkpoint_bundle(
                checkpoint_height,
                checkpoint_block_hash.as_str(),
                checkpoint_state_root.as_str(),
            )),
        )
        .expect("build checkpoint only discoverable through peer-head lookup")
        .expect("checkpoint message");
    let engine_a = PosNodeEngine::new(&config_a).expect("lineage authority engine");
    super::super::storage_replication_live_retained_boundary_tests::attach_production_lineage_envelope(
        &mut replication_a,
        world_id,
        checkpoint_height,
        CheckpointLineageHeadV1 {
            height: checkpoint_height,
            block_hash: format!("block-{checkpoint_height}"),
            state_root: checkpoint_state_root.clone(),
            execution_block_hash: format!("exec-block-{checkpoint_height}"),
            execution_state_root: checkpoint_state_root.clone(),
        },
        &[&engine_a],
    );
    let fetch_protocols = Arc::new(Mutex::new(Vec::new()));
    let checkpoint_fetch_available = Arc::new(AtomicBool::new(initial_checkpoint_fetch_available));
    let checkpoint_fetch_not_found = Arc::new(AtomicBool::new(initial_checkpoint_fetch_not_found));
    let peer_head = Arc::new(Mutex::new(match initial_peer_head {
        InitialPeerHead::Unavailable | InitialPeerHead::UnavailableWithObservedHigh => {
            super::super::replication::FetchHeadResponse {
                found: false,
                head: None,
            }
        }
        InitialPeerHead::HighCheckpoint => super::super::replication::FetchHeadResponse {
            found: true,
            head: Some(super::super::replication::ReplicationHeadSummary {
                world_id: world_id.to_string(),
                height: checkpoint_height,
                block_hash: format!("block-{checkpoint_height}"),
                state_root: checkpoint_state_root.clone(),
                timestamp_ms: 6_164,
            }),
        },
        InitialPeerHead::StaleHeightOne => super::super::replication::FetchHeadResponse {
            found: true,
            head: Some(super::super::replication::ReplicationHeadSummary {
                world_id: world_id.to_string(),
                height: 1,
                block_hash: "block-1".to_string(),
                state_root: "peer-exec-state-1".to_string(),
                timestamp_ms: 6_100,
            }),
        },
    }));
    let high_peer_head = super::super::replication::FetchHeadResponse {
        found: true,
        head: Some(super::super::replication::ReplicationHeadSummary {
            world_id: world_id.to_string(),
            height: checkpoint_height,
            block_hash: format!("block-{checkpoint_height}"),
            state_root: checkpoint_state_root.clone(),
            timestamp_ms: 6_164,
        }),
    };
    let network: Arc<
        dyn oasis7_proto::distributed_net::DistributedNetwork<WorldError> + Send + Sync,
    > = Arc::new(PeerHeadCheckpointNetwork {
        inner: Arc::new(TestInMemoryNetwork::default()),
        fetch_protocols: Arc::clone(&fetch_protocols),
        head: Arc::clone(&peer_head),
        checkpoint_fetch_available: Arc::clone(&checkpoint_fetch_available),
        checkpoint_fetch_not_found: Arc::clone(&checkpoint_fetch_not_found),
        connected_peer_ids: vec!["node-a".to_string(), "node-c".to_string()],
    });
    register_replication_fetch_handlers(
        &NodeReplicationNetworkHandle::new(Arc::clone(&network)),
        &replication_config_a,
        world_id,
        &config_a.network_policy,
    )
    .expect("register checkpoint providers");
    let handle_b = NodeReplicationNetworkHandle::new(Arc::clone(&network));
    let handle_b = if stale_dht_height_one {
        let dht = Arc::new(TestReplicaMaintenanceDht::new("node-a", "node-b"));
        dht.put_world_head(
            world_id,
            &WorldHeadAnnounce {
                world_id: world_id.to_string(),
                height: 1,
                block_hash: "block-1".to_string(),
                state_root: "peer-exec-state-1".to_string(),
                timestamp_ms: 6_100,
                signature: String::new(),
            },
        )
        .expect("seed stale DHT height-one candidate");
        handle_b.with_dht(dht)
    } else {
        handle_b
    };
    let mut endpoint_b =
        ReplicationNetworkEndpoint::new(&handle_b, world_id, true, &config_b.network_policy)
            .expect("fresh observer endpoint");
    let mut replication_b =
        ReplicationRuntime::new(config_b.replication.as_ref().expect("repl b"), "node-b")
            .expect("fresh observer runtime");
    let mut engine_b = PosNodeEngine::new(&config_b).expect("fresh observer engine");
    if initial_peer_head == InitialPeerHead::UnavailableWithObservedHigh {
        engine_b.network_committed_height = checkpoint_height;
        seed_consistent_high_peer_heads(&mut engine_b, checkpoint_height);
    }
    let mut execution_hook = BootstrapBeforeIncrementalHook {
        installed: Vec::new(),
        incremental_commits: Vec::new(),
        rollback_heights: Vec::new(),
    };
    endpoint_b
        .publish_replication(&height_one_message)
        .expect("publish only the incompatible height-one tail in tick one");

    engine_b
        .tick(
            "node-b",
            world_id,
            6_200,
            None,
            Some(&mut replication_b),
            Some(&mut endpoint_b),
            None,
            Vec::new(),
            Some(&mut execution_hook),
        )
        .expect("peer-head checkpoint bootstrap must precede first height-one execution");

    if initial_peer_head != InitialPeerHead::HighCheckpoint || !initial_checkpoint_fetch_available {
        assert!(
            execution_hook.incremental_commits.is_empty(),
            "fresh observer must defer height one while peer-head preflight is temporarily unavailable: {:?}",
            execution_hook.incremental_commits
        );
        assert_eq!(engine_b.committed_height, 0);
        assert_eq!(engine_b.replication_persisted_height, 0);

        if initial_peer_head != InitialPeerHead::HighCheckpoint {
            *peer_head
                .lock()
                .expect("publish delayed peer checkpoint head") = high_peer_head;
        }
        if !initial_checkpoint_fetch_not_found {
            checkpoint_fetch_available.store(true, Ordering::SeqCst);
            checkpoint_fetch_not_found.store(false, Ordering::SeqCst);
        }

        engine_b
            .tick(
                "node-b",
                world_id,
                6_300,
                None,
                Some(&mut replication_b),
                Some(&mut endpoint_b),
                None,
                Vec::new(),
                Some(&mut execution_hook),
            )
            .expect("peer-head checkpoint bootstrap must precede deferred height-one execution");
    }

    if initial_checkpoint_fetch_not_found {
        assert!(
            execution_hook.installed.is_empty(),
            "missing checkpoint closure must remain fail-closed: {:?}",
            execution_hook.installed
        );
        assert!(execution_hook.incremental_commits.is_empty());
        assert_eq!(engine_b.committed_height, 0);
        assert_eq!(engine_b.replication_persisted_height, 0);
        let _ = fs::remove_dir_all(&dir_a);
        let _ = fs::remove_dir_all(&dir_b);
        return;
    }
    assert_eq!(execution_hook.installed, vec![checkpoint_height]);
    assert!(
        execution_hook.incremental_commits.is_empty(),
        "fresh observer must not execute height one before a peer-head checkpoint bootstrap: {:?}",
        execution_hook.incremental_commits
    );
    assert!(
        execution_hook.rollback_heights.is_empty(),
        "fresh observer must not attempt unavailable height-zero rollback: {:?}",
        execution_hook.rollback_heights
    );
    assert_eq!(engine_b.committed_height, checkpoint_height);
    assert_eq!(engine_b.replication_persisted_height, checkpoint_height);
    if stale_dht_height_one {
        assert_stale_dht_checkpoint_provenance(
            &replication_b,
            world_id,
            checkpoint_height,
            checkpoint_block_hash.as_str(),
            checkpoint_state_root.as_str(),
            &dir_b,
        );
    }
    let fetch_protocols = fetch_protocols
        .lock()
        .expect("lock observed checkpoint fetch protocols")
        .clone();
    assert!(
        fetch_protocols
            .iter()
            .any(|protocol| protocol == REPLICATION_FETCH_COMMIT_PROTOCOL),
        "peer-head checkpoint bootstrap must fetch the checkpoint descriptor: {fetch_protocols:?}"
    );
    assert!(
        fetch_protocols
            .iter()
            .any(|protocol| protocol == REPLICATION_FETCH_BLOB_PROTOCOL),
        "peer-head checkpoint bootstrap must fetch the checkpoint closure: {fetch_protocols:?}"
    );
    let _ = fs::remove_dir_all(&dir_a);
    let _ = fs::remove_dir_all(&dir_b);
}
include!("tests_storage_replication_stale_dht_checkpoint.rs");
include!("tests_storage_replication_stale_dht_checkpoint_long_probe.rs");
