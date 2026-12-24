use super::*;

#[test]
fn fetch_commit_handler_rejects_same_size_corrupt_checkpoint_member_before_provider_publication() {
    let world_id = "world-fetch-commit-corrupt-checkpoint-no-publication";
    let dir = temp_dir("fetch-commit-corrupt-checkpoint-no-publication");
    let (_, public_key) = deterministic_keypair_hex(198);
    let config = NodeConfig::new("node-storage", world_id, NodeRole::Storage)
        .expect("config")
        .with_replication(
            signed_replication_config(dir.clone(), 198)
                .with_fetch_requester_allowlist(vec![public_key])
                .expect("fetch allowlist"),
        );
    let mut replication = ReplicationRuntime::new(
        config.replication.as_ref().expect("replication"),
        "node-storage",
    )
    .expect("runtime");
    let height = 64;
    let bundle = test_execution_checkpoint_bundle(height, "exec-block-64", "exec-state-64");
    let message = replication
        .build_local_commit_message_with_checkpoint(
            "node-storage",
            world_id,
            7_064,
            &PosDecision {
                height,
                slot: height,
                epoch: 0,
                proposer_id: "node-storage".to_string(),
                status: PosConsensusStatus::Committed,
                block_hash: "block-64".to_string(),
                action_root: empty_action_root(),
                committed_actions: Vec::new(),
                approved_stake: 100,
                rejected_stake: 0,
                required_stake: 67,
                total_stake: 100,
            },
            Some("exec-block-64"),
            Some("exec-state-64"),
            Some(bundle.clone()),
        )
        .expect("build checkpoint message")
        .expect("checkpoint message");
    let payload = parse_replication_commit_payload(message.payload.as_slice())
        .expect("parse checkpoint payload");
    let descriptor = payload.execution_checkpoint.expect("checkpoint descriptor");
    let corrupt_hash = descriptor
        .blobs
        .first()
        .expect("checkpoint blob descriptor")
        .content_hash
        .clone();
    let corrupt_bytes = vec![0_u8; bundle.blobs.first().expect("checkpoint blob").bytes.len()];
    assert_ne!(
        oasis7_cas::blake3_hex(corrupt_bytes.as_slice()),
        corrupt_hash,
        "fixture must contain a same-size, wrong-hash checkpoint member"
    );
    fs::write(
        dir.join("store")
            .join("blobs")
            .join(format!("{corrupt_hash}.blob")),
        corrupt_bytes.as_slice(),
    )
    .expect("seed corrupt checkpoint member at its expected CAS path");

    let network: Arc<
        dyn oasis7_proto::distributed_net::DistributedNetwork<WorldError> + Send + Sync,
    > = Arc::new(TestInMemoryNetwork::default());
    let dht = Arc::new(TestReplicaMaintenanceDht::new(
        "remote-provider",
        "storage-provider",
    ));
    let handle = NodeReplicationNetworkHandle::new(Arc::clone(&network))
        .with_dht(dht.clone())
        .with_local_provider_id("storage-provider");
    register_replication_fetch_handlers(
        &handle,
        config.replication.as_ref().expect("replication"),
        world_id,
        &config.network_policy,
    )
    .expect("register fetch handlers");

    let request = replication
        .build_fetch_commit_request(world_id, height)
        .expect("fetch request");
    let response_payload = network
        .request(
            REPLICATION_FETCH_COMMIT_PROTOCOL,
            serde_json::to_vec(&request)
                .expect("encode request")
                .as_slice(),
        )
        .expect("fetch commit response");
    let response: super::super::replication::FetchCommitResponse =
        serde_json::from_slice(&response_payload).expect("decode response");
    assert!(
        response.found,
        "handler should still return the persisted commit"
    );

    let marker_height = height + 1;
    let marker_message = replication
        .build_local_commit_message(
            "node-storage",
            world_id,
            7_065,
            &PosDecision {
                height: marker_height,
                slot: marker_height,
                epoch: 0,
                proposer_id: "node-storage".to_string(),
                status: PosConsensusStatus::Committed,
                block_hash: "block-65".to_string(),
                action_root: empty_action_root(),
                committed_actions: Vec::new(),
                approved_stake: 100,
                rejected_stake: 0,
                required_stake: 67,
                total_stake: 100,
            },
            None,
            None,
        )
        .expect("build completion marker")
        .expect("completion marker");
    let marker_request = replication
        .build_fetch_commit_request(world_id, marker_height)
        .expect("marker fetch request");
    let marker_response_payload = network
        .request(
            REPLICATION_FETCH_COMMIT_PROTOCOL,
            serde_json::to_vec(&marker_request)
                .expect("encode marker request")
                .as_slice(),
        )
        .expect("marker fetch commit response");
    let marker_response: super::super::replication::FetchCommitResponse =
        serde_json::from_slice(&marker_response_payload).expect("decode marker response");
    assert!(marker_response.found, "completion marker should be served");

    let marker_published = wait_until(Instant::now() + Duration::from_secs(2), || {
        dht.published_records()
            .iter()
            .any(|(published_world, content_hash, provider_id)| {
                published_world == world_id
                    && content_hash == &marker_message.record.content_hash
                    && provider_id == "storage-provider"
            })
    });
    assert!(
        marker_published,
        "completion marker must publish after the corrupt job reaches terminal failure, got {:?}",
        dht.published_records()
    );
    let published = dht.published_records();
    assert!(
        published
            == vec![(
                world_id.to_string(),
                marker_message.record.content_hash.clone(),
                "storage-provider".to_string(),
            )],
        "corrupt checkpoint closure must not advertise the payload or any checkpoint member: {:?}",
        published
    );
    let _ = fs::remove_dir_all(&dir);
}

#[derive(Clone, Default)]
struct BlockingCheckpointProviderDht {
    entered_publish: Arc<(Mutex<bool>, Condvar)>,
    release_publish: Arc<(Mutex<bool>, Condvar)>,
}

impl BlockingCheckpointProviderDht {
    fn wait_until_publish_entered(&self, timeout: Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        let (lock, cvar) = &*self.entered_publish;
        let mut entered = lock.lock().expect("lock entered_publish");
        while !*entered {
            let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now()) else {
                return false;
            };
            let (next_entered, _) = cvar
                .wait_timeout(entered, remaining)
                .expect("wait entered_publish");
            entered = next_entered;
        }
        true
    }

    fn release(&self) {
        let (lock, cvar) = &*self.release_publish;
        *lock.lock().expect("lock release_publish") = true;
        cvar.notify_all();
    }
}

impl proto_dht::DistributedDht<WorldError> for BlockingCheckpointProviderDht {
    fn publish_provider(
        &self,
        _world_id: &str,
        _content_hash: &str,
        _provider_id: &str,
    ) -> Result<(), WorldError> {
        let (entered_lock, entered_cvar) = &*self.entered_publish;
        *entered_lock.lock().expect("lock entered_publish") = true;
        entered_cvar.notify_all();

        let (release_lock, release_cvar) = &*self.release_publish;
        let mut released = release_lock.lock().expect("lock release_publish");
        while !*released {
            released = release_cvar.wait(released).expect("wait release_publish");
        }
        Ok(())
    }

    fn publish_provider_best_effort(
        &self,
        _world_id: &str,
        _content_hash: &str,
        _provider_id: &str,
    ) -> Result<(), WorldError> {
        let (entered_lock, entered_cvar) = &*self.entered_publish;
        *entered_lock.lock().expect("lock entered_publish") = true;
        entered_cvar.notify_all();
        Ok(())
    }

    fn get_providers(
        &self,
        _world_id: &str,
        _content_hash: &str,
    ) -> Result<Vec<ProviderRecord>, WorldError> {
        Ok(Vec::new())
    }

    fn put_world_head(&self, _world_id: &str, _head: &WorldHeadAnnounce) -> Result<(), WorldError> {
        Ok(())
    }

    fn get_world_head(&self, _world_id: &str) -> Result<Option<WorldHeadAnnounce>, WorldError> {
        Ok(None)
    }

    fn put_membership_directory(
        &self,
        _world_id: &str,
        _snapshot: &MembershipDirectorySnapshot,
    ) -> Result<(), WorldError> {
        Ok(())
    }

    fn get_membership_directory(
        &self,
        _world_id: &str,
    ) -> Result<Option<MembershipDirectorySnapshot>, WorldError> {
        Ok(None)
    }

    fn put_peer_record(
        &self,
        _world_id: &str,
        _record: &SignedPeerRecord,
    ) -> Result<(), WorldError> {
        Ok(())
    }

    fn get_peer_record(
        &self,
        _world_id: &str,
        _peer_id: &str,
    ) -> Result<Option<SignedPeerRecord>, WorldError> {
        Ok(None)
    }
}

#[test]
fn fetch_commit_handler_does_not_block_on_checkpoint_provider_publish() {
    let world_id = "world-fetch-commit-provider-publish-nonblocking";
    let dir = temp_dir("fetch-commit-provider-publish-nonblocking");
    let (_, public_key) = deterministic_keypair_hex(253);
    let replication_config = signed_replication_config(dir.clone(), 253)
        .with_fetch_requester_allowlist(vec![public_key])
        .expect("fetch allowlist");
    let config = NodeConfig::new("node-storage", world_id, NodeRole::Storage)
        .expect("config")
        .with_replication(replication_config.clone());
    let mut replication = ReplicationRuntime::new(
        config.replication.as_ref().expect("replication"),
        "node-storage",
    )
    .expect("runtime");
    let height = 64;
    let decision = PosDecision {
        height,
        slot: height,
        epoch: 0,
        proposer_id: "node-a".to_string(),
        status: PosConsensusStatus::Committed,
        block_hash: "block-64".to_string(),
        action_root: empty_action_root(),
        committed_actions: Vec::new(),
        approved_stake: 100,
        rejected_stake: 0,
        required_stake: 67,
        total_stake: 100,
    };
    replication
        .build_local_commit_message_with_checkpoint(
            "node-storage",
            world_id,
            7_064,
            &decision,
            Some("exec-block-64"),
            Some("exec-state-64"),
            Some(test_execution_checkpoint_bundle(
                height,
                "exec-block-64",
                "exec-state-64",
            )),
        )
        .expect("build checkpoint message")
        .expect("message");

    let network_impl = Arc::new(TestInMemoryNetwork::default());
    let network: Arc<
        dyn oasis7_proto::distributed_net::DistributedNetwork<WorldError> + Send + Sync,
    > = network_impl.clone();
    let dht = Arc::new(BlockingCheckpointProviderDht::default());
    let handle = NodeReplicationNetworkHandle::new(Arc::clone(&network))
        .with_dht(dht.clone())
        .with_local_provider_id("storage-provider");
    register_replication_fetch_handlers_with_checkpoint_export(
        &handle,
        &replication_config,
        "node-storage",
        world_id,
        &config.network_policy,
        None,
    )
    .expect("register fetch handlers");

    let request = replication
        .build_fetch_commit_request(world_id, height)
        .expect("fetch request");
    let payload = serde_json::to_vec(&request).expect("encode request");
    let started_at = std::time::Instant::now();
    let response = network
        .request(REPLICATION_FETCH_COMMIT_PROTOCOL, payload.as_slice())
        .expect("fetch response");

    assert!(
        started_at.elapsed() < Duration::from_millis(500),
        "fetch-commit handler should return before checkpoint provider publish completes"
    );
    let decoded: FetchCommitResponse =
        serde_json::from_slice(response.as_slice()).expect("decode fetch response");
    assert!(decoded.found);
    assert!(
        dht.wait_until_publish_entered(Duration::from_secs(1)),
        "checkpoint provider publish should still be scheduled in the background"
    );
    dht.release();

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn observer_gap_sync_recovers_local_state_block_with_retained_checkpoint() {
    let _nonce_lock =
        super::super::storage_replication_first_ready_checkpoint_tests::lock_checkpoint_probe_nonce(
        );
    let world_id = "world-gap-sync-retained-window-below-head";
    let dir_a = temp_dir("gap-sync-retained-window-below-head-a");
    let dir_b = temp_dir("gap-sync-retained-window-below-head-b");
    let PairedReplicationConfigs {
        replication_config_a,
        config_a,
        config_b,
        ..
    } = paired_replication_node_configs(
        world_id,
        (&dir_a, 250),
        (&dir_b, 251),
        NodeRole::Observer,
        false,
        &[("node-a", 100, 250)],
    );

    let mut replication_a =
        ReplicationRuntime::new(config_a.replication.as_ref().expect("repl a"), "node-a")
            .expect("runtime a");
    let mut provider_hashes = Vec::<String>::new();
    for height in [64_u64, 300_u64] {
        let decision = PosDecision {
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
        };
        let execution_block_hash = format!("exec-block-{height}");
        let execution_state_root = format!("exec-state-{height}");
        let checkpoint = (height == 64).then(|| {
            test_execution_checkpoint_bundle(height, &execution_block_hash, &execution_state_root)
        });
        if let Some(bundle) = checkpoint.as_ref() {
            provider_hashes.push(oasis7_cas::blake3_hex(bundle.manifest_json.as_slice()));
            provider_hashes.extend(bundle.blobs.iter().map(|blob| blob.content_hash.clone()));
        }
        let message = replication_a
            .build_local_commit_message_with_checkpoint(
                "node-a",
                world_id,
                7_000 + i64::try_from(height).expect("height fits i64"),
                &decision,
                Some(execution_block_hash.as_str()),
                Some(execution_state_root.as_str()),
                checkpoint,
            )
            .expect("build local message")
            .expect("message");
        provider_hashes.push(message.record.content_hash);
    }

    let network_impl = Arc::new(ProviderAwareTestNetwork::new(
        dir_a.clone(),
        "node-a-provider",
    ));
    let network: Arc<
        dyn oasis7_proto::distributed_net::DistributedNetwork<WorldError> + Send + Sync,
    > = network_impl.clone();
    register_replication_fetch_handlers(
        &NodeReplicationNetworkHandle::new(Arc::clone(&network)),
        &replication_config_a,
        world_id,
        &config_a.network_policy,
    )
    .expect("register fetch handlers");
    let dht = Arc::new(TestReplicaMaintenanceDht::new(
        "node-a-provider",
        "node-b-provider",
    ));
    for hash in &provider_hashes {
        dht.seed_provider(hash, "node-a-provider");
    }
    let handle_b = NodeReplicationNetworkHandle::new(Arc::clone(&network))
        .with_dht(dht.clone())
        .with_local_provider_id("node-b-provider");
    let endpoint_b =
        ReplicationNetworkEndpoint::new(&handle_b, world_id, false, &config_b.network_policy)
            .expect("endpoint b");
    let mut replication_b =
        ReplicationRuntime::new(config_b.replication.as_ref().expect("repl b"), "node-b")
            .expect("runtime b");
    let mut engine_b = PosNodeEngine::new(&config_b).expect("engine b");
    engine_b.network_committed_height = 300;
    engine_b.last_replication_gap_sync_blocked_height = Some(1);
    engine_b.last_replication_gap_sync_blocked_reason = Some(
        "replication gap sync local state blocked: deterministic execution/state failure at height 1: execution driver peer mismatch"
            .to_string(),
    );
    let mut execution_hook = CheckpointInstallingExecutionHook {
        installed: Vec::new(),
        sequential_commits: Vec::new(),
    };

    engine_b
        .sync_missing_replication_commits(
            &endpoint_b,
            "node-b",
            world_id,
            Some(&mut replication_b),
            Some(&mut execution_hook),
        )
        .expect("retained-window checkpoint gap sync");

    assert_eq!(execution_hook.installed, vec![64]);
    assert!(
        execution_hook.sequential_commits.is_empty(),
        "deterministic local-state block must still prevent sequential replay"
    );
    assert_eq!(engine_b.committed_height, 64);
    assert_eq!(engine_b.replication_persisted_height, 64);
    assert_eq!(engine_b.last_execution_height, 64);
    assert_eq!(
        engine_b.execution_binding_for_height(64),
        Some(("exec-block-64", "exec-state-64"))
    );
    assert_eq!(engine_b.last_replication_gap_sync_blocked_height, None);
    assert_eq!(engine_b.last_replication_gap_sync_blocked_reason, None);
    let provider_attempts = network_impl.provider_attempts();
    assert!(
        provider_attempts.iter().any(|providers| providers
            .iter()
            .any(|provider| provider == "node-a-provider")),
        "expected retained checkpoint sync to route blob fetches through DHT providers, attempts={provider_attempts:?}"
    );
    let _ = fs::remove_dir_all(&dir_a);
    let _ = fs::remove_dir_all(&dir_b);
}
