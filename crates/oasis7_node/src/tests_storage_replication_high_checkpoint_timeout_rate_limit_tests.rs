use super::*;

#[test]
fn high_checkpoint_rate_limited_provider_falls_through_to_next_advertised_provider() {
    let _nonce_lock =
        super::super::storage_replication_first_ready_checkpoint_tests::lock_checkpoint_probe_nonce(
        );
    let world_id = "world-gap-sync-provider-rate-limit-failover";
    let mut fixture = provider_rate_limit_checkpoint_fixture(world_id, 246, 247);
    fixture.network.set_rate_limited_providers(&["provider-a"]);
    let mut install_hook = CheckpointInstallingExecutionHook {
        installed: Vec::new(),
    };

    fixture
        .engine
        .sync_missing_replication_commits(
            &fixture.endpoint,
            "node-b",
            world_id,
            Some(&mut fixture.replication),
            Some(&mut install_hook),
        )
        .expect("provider-b should complete checkpoint install after provider-a rate limit");

    assert_eq!(
        install_hook.installed,
        vec![fixture.checkpoint_height],
        "checkpoint sync did not install; committed_height={} persisted_height={} provider_attempts={:?}",
        fixture.engine.committed_height,
        fixture.engine.replication_persisted_height,
        fixture.network.provider_attempts(),
    );
    assert!(
        fixture
            .network
            .provider_attempts()
            .chunks(2)
            .all(|attempts| attempts == ["provider-a", "provider-b"]),
        "structured provider-a rate limit must not prevent trying provider-b: {:?}",
        fixture.network.provider_attempts(),
    );
    assert_eq!(
        fixture.engine.last_replication_gap_sync_blocked_height,
        None
    );
    fixture.cleanup();
}

#[test]
fn high_checkpoint_stale_or_rate_limited_dht_provider_falls_through_to_connected_complete_peer() {
    let _nonce_lock =
        super::super::storage_replication_first_ready_checkpoint_tests::lock_checkpoint_probe_nonce(
        );
    for (world_id, seed_a, seed_b, rate_limited) in [
        (
            "world-gap-sync-stale-dht-provider-failover",
            249,
            250,
            false,
        ),
        (
            "world-gap-sync-rate-limited-sole-dht-provider-failover",
            250,
            251,
            true,
        ),
    ] {
        let mut fixture = provider_rate_limit_checkpoint_fixture(world_id, seed_a, seed_b);
        fixture.dht.set_providers(&["provider-a"]);
        if rate_limited {
            fixture.network.set_rate_limited_providers(&["provider-a"]);
        } else {
            fixture.network.set_not_found_providers(&["provider-a"]);
        }
        fixture.network.set_connected_peers(&["provider-b"]);
        let mut install_hook = CheckpointInstallingExecutionHook {
            installed: Vec::new(),
        };

        fixture
            .engine
            .sync_missing_replication_commits(
                &fixture.endpoint,
                "node-b",
                world_id,
                Some(&mut fixture.replication),
                Some(&mut install_hook),
            )
            .expect("connected provider-b must complete checkpoint closure");

        assert_eq!(install_hook.installed, vec![fixture.checkpoint_height]);
        assert!(
            fixture
                .network
                .provider_attempts()
                .contains(&"provider-b".to_string()),
            "routing must attempt connected provider-b: {:?}",
            fixture.network.provider_attempts(),
        );
        assert_eq!(
            fixture.engine.last_replication_gap_sync_blocked_height,
            None
        );
        fixture.cleanup();
    }
}

#[test]
fn high_checkpoint_rate_limited_sole_dht_and_connected_peer_enters_cooldown() {
    let _nonce_lock =
        super::super::storage_replication_first_ready_checkpoint_tests::lock_checkpoint_probe_nonce(
        );
    let world_id = "world-gap-sync-rate-limited-sole-dht-and-connected-peer";
    let mut fixture = provider_rate_limit_checkpoint_fixture(world_id, 252, 253);
    fixture.dht.set_providers(&["provider-a"]);
    fixture
        .network
        .set_rate_limited_providers(&["provider-a", "provider-b"]);
    fixture.network.set_connected_peers(&["provider-b"]);
    let mut install_hook = CheckpointInstallingExecutionHook {
        installed: Vec::new(),
    };

    fixture
        .engine
        .sync_missing_replication_commits(
            &fixture.endpoint,
            "node-b",
            world_id,
            Some(&mut fixture.replication),
            Some(&mut install_hook),
        )
        .expect("all eligible fetch routes being rate-limited should enter cooldown");

    assert_eq!(
        fixture.network.provider_attempts(),
        vec!["provider-a".to_string(), "provider-b".to_string()],
        "the sole advertised route and distinct connected fallback must both be attempted",
    );
    assert!(install_hook.installed.is_empty());
    assert_eq!(
        fixture.engine.last_replication_gap_sync_blocked_height,
        Some(1)
    );

    fixture
        .engine
        .sync_missing_replication_commits(
            &fixture.endpoint,
            "node-b",
            world_id,
            Some(&mut fixture.replication),
            Some(&mut install_hook),
        )
        .expect("bounded cooldown should suppress an immediate retry");
    assert_eq!(fixture.network.provider_attempts().len(), 2);
    fixture.cleanup();
}

#[test]
fn high_checkpoint_without_complete_provider_stays_fail_closed_with_blob_hash() {
    let _nonce_lock =
        super::super::storage_replication_first_ready_checkpoint_tests::lock_checkpoint_probe_nonce(
        );
    let world_id = "world-gap-sync-no-complete-checkpoint-provider";
    let mut fixture = provider_rate_limit_checkpoint_fixture(world_id, 251, 252);
    fixture.dht.set_providers(&["provider-a"]);
    fixture
        .network
        .set_not_found_providers(&["provider-a", "provider-b"]);
    fixture.network.set_connected_peers(&["provider-b"]);
    let mut install_hook = CheckpointInstallingExecutionHook {
        installed: Vec::new(),
    };

    let err = fixture
        .engine
        .sync_missing_replication_commits(
            &fixture.endpoint,
            "node-b",
            world_id,
            Some(&mut fixture.replication),
            Some(&mut install_hook),
        )
        .expect_err(
            "checkpoint install must fail closed when no route can serve a complete closure",
        );

    assert!(install_hook.installed.is_empty());
    assert!(
        err.to_string()
            .contains("execution checkpoint blob not found hash="),
        "failure must retain an actionable missing-closure signature: {err}",
    );
    fixture.cleanup();
}

#[test]
fn high_checkpoint_all_sidecarless_providers_are_attempted_but_authoritative_validation_stays_fail_closed()
 {
    let _nonce_lock =
        super::super::storage_replication_first_ready_checkpoint_tests::lock_checkpoint_probe_nonce(
        );
    let world_id = "world-gap-sync-all-sidecarless-providers-fail-closed";
    let mut fixture = provider_rate_limit_checkpoint_fixture(world_id, 254, 255);
    fixture
        .network
        .set_connected_peers(&["provider-a", "provider-b"]);
    let expected_head = WorldHeadAnnounce {
        world_id: world_id.to_string(),
        height: fixture.checkpoint_height,
        block_hash: format!("block-{}", fixture.checkpoint_height),
        state_root: format!("exec-state-{}", fixture.checkpoint_height),
        timestamp_ms: 8_000,
        signature: String::new(),
    };
    let mut install_hook = CheckpointInstallingExecutionHook {
        installed: Vec::new(),
    };
    let mut execution_hook: Option<&mut dyn NodeExecutionHook> = Some(&mut install_hook);
    let mut progress_callback: Option<
        &mut dyn FnMut(NodeConsensusSnapshot) -> Result<(), NodeError>,
    > = None;

    let result = fixture
        .engine
        .try_sync_high_replication_checkpoint_boundary(
            &fixture.endpoint,
            "node-b",
            world_id,
            &mut fixture.replication,
            fixture.checkpoint_height,
            0,
            Some(&expected_head),
            &mut execution_hook,
            &mut progress_callback,
        );

    assert!(!result.expect("sidecar-less candidate should be rejected"));
    assert_eq!(
        fixture.network.commit_attempts(),
        vec![fixture.checkpoint_height, fixture.checkpoint_height],
        "all eligible providers must be attempted before the authoritative gate rejects the candidate",
    );
    assert!(
        install_hook.installed.is_empty(),
        "sidecar-less provider responses must not install a checkpoint: {:?}",
        install_hook.installed,
    );
    assert_eq!(fixture.engine.committed_height, 0);
    assert_eq!(fixture.engine.replication_persisted_height, 0);
    assert_eq!(fixture.engine.last_execution_height, 0);
    assert!(
        fixture
            .replication
            .load_commit_message_by_height(world_id, fixture.checkpoint_height)
            .expect("inspect rejected checkpoint persistence")
            .is_none(),
        "rejected sidecar-less checkpoint must not be persisted",
    );
    fixture.cleanup();
}

#[test]
fn high_checkpoint_all_rate_limited_providers_cool_down_then_resume_from_cached_blobs() {
    let _nonce_lock =
        super::super::storage_replication_first_ready_checkpoint_tests::lock_checkpoint_probe_nonce(
        );
    let world_id = "world-gap-sync-provider-rate-limit-resume";
    let mut fixture = provider_rate_limit_checkpoint_fixture(world_id, 248, 249);
    fixture
        .replication
        .store_blob_by_hash(
            fixture.manifest_hash.as_str(),
            fixture.manifest_bytes.as_slice(),
        )
        .expect("cache checkpoint manifest");
    fixture
        .network
        .set_rate_limited_providers(&["provider-a", "provider-b"]);
    let mut install_hook = CheckpointInstallingExecutionHook {
        installed: Vec::new(),
    };

    fixture
        .engine
        .sync_missing_replication_commits(
            &fixture.endpoint,
            "node-b",
            world_id,
            Some(&mut fixture.replication),
            Some(&mut install_hook),
        )
        .expect("all-provider rate limit should enter cooldown without failing sync");
    assert!(install_hook.installed.is_empty());
    assert_eq!(
        fixture.network.provider_attempts(),
        vec!["provider-a".to_string(), "provider-b".to_string()],
        "all advertised providers should be exhausted before cooldown"
    );
    assert_eq!(
        fixture.engine.last_replication_gap_sync_blocked_height,
        Some(1),
        "checkpoint rate limit cooldown belongs to the blocked gap height"
    );

    fixture
        .engine
        .sync_missing_replication_commits(
            &fixture.endpoint,
            "node-b",
            world_id,
            Some(&mut fixture.replication),
            Some(&mut install_hook),
        )
        .expect("cooldown should safely suppress immediate retry");
    assert_eq!(fixture.network.provider_attempts().len(), 2);

    fixture.network.set_rate_limited_providers(&[]);
    fixture.engine.last_replication_gap_sync_blocked_at_ms = Some(
        crate::runtime_util::now_unix_ms() - REPLICATION_GAP_SYNC_FETCH_BLOB_RATE_LIMIT_COOLDOWN_MS,
    );
    fixture
        .engine
        .sync_missing_replication_commits(
            &fixture.endpoint,
            "node-b",
            world_id,
            Some(&mut fixture.replication),
            Some(&mut install_hook),
        )
        .expect("checkpoint install should resume after the cooldown using cached manifest blob");

    assert_eq!(install_hook.installed, vec![fixture.checkpoint_height]);
    assert_eq!(
        fixture.network.provider_attempts(),
        vec![
            "provider-a".to_string(),
            "provider-b".to_string(),
            "provider-a".to_string(),
            "provider-a".to_string(),
        ],
        "resume should reuse the cached manifest instead of fetching it again"
    );
    assert_eq!(
        fixture.engine.last_replication_gap_sync_blocked_height,
        None
    );
    fixture.cleanup();
}

#[test]
fn observer_gap_sync_continues_checkpoint_candidates_after_protocol_or_dht_head_timeout() {
    let _nonce_lock =
        super::super::storage_replication_first_ready_checkpoint_tests::lock_checkpoint_probe_nonce(
        );
    for (label, seed_a, seed_b, timestamp_ms, use_timeout_dht) in [
        ("protocol-omitted", 252_u8, 253_u8, 7_000_i64, false),
        ("dht-head-timeout", 254_u8, 255_u8, 7_500_i64, true),
    ] {
        let world_id = format!("world-gap-sync-{label}-then-checkpoint");
        let dir_a = temp_dir(&format!("gap-sync-{label}-then-checkpoint-a"));
        let dir_b = temp_dir(&format!("gap-sync-{label}-then-checkpoint-b"));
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
            .with_fetch_requester_allowlist(vec![public_key_b.clone()])
            .expect("fetch allowlist a");
        let replication_config_b = signed_replication_config(dir_b.clone(), seed_b)
            .with_remote_writer_allowlist(vec![public_key_a])
            .expect("allowlist b")
            .with_fetch_requester_allowlist(vec![public_key_b])
            .expect("fetch allowlist b");
        let config_a = NodeConfig::new("node-a", world_id.as_str(), NodeRole::Sequencer)
            .expect("config a")
            .with_pos_config(pos_config.clone())
            .expect("pos config a")
            .with_replication(replication_config_a);
        let config_b = NodeConfig::new("node-b", world_id.as_str(), NodeRole::Observer)
            .expect("config b")
            .with_pos_config(pos_config)
            .expect("pos config b")
            .with_replication(replication_config_b.clone());

        let checkpoint_height = REPLICATION_GAP_SYNC_MAX_HEIGHTS_PER_POLL;
        let advertised_height = checkpoint_height + 2;
        let mut replication_a =
            ReplicationRuntime::new(config_a.replication.as_ref().expect("repl a"), "node-a")
                .expect("runtime a");
        let execution_block_hash = format!("exec-block-{checkpoint_height}");
        let execution_state_root = format!("exec-state-{checkpoint_height}");
        let checkpoint_bundle = test_execution_checkpoint_bundle(
            checkpoint_height,
            execution_block_hash.as_str(),
            execution_state_root.as_str(),
        );
        let message = replication_a
            .build_local_commit_message_with_checkpoint(
                "node-a",
                world_id.as_str(),
                timestamp_ms,
                &committed_decision(checkpoint_height, 100, 67),
                Some(execution_block_hash.as_str()),
                Some(execution_state_root.as_str()),
                Some(checkpoint_bundle.clone()),
            )
            .expect("build checkpoint message")
            .expect("checkpoint message");

        let network_impl = Arc::new(TimeoutThenCheckpointNetwork {
            advertised_height,
            ..Default::default()
        });
        network_impl
            .messages
            .lock()
            .expect("lock messages")
            .insert(checkpoint_height, message.clone());
        let mut blobs = network_impl.blobs.lock().expect("lock blobs");
        blobs.insert(message.record.content_hash.clone(), message.payload.clone());
        blobs.insert(
            oasis7_cas::blake3_hex(message.payload.as_slice()),
            message.payload.clone(),
        );
        blobs.insert(
            oasis7_cas::blake3_hex(checkpoint_bundle.manifest_json.as_slice()),
            checkpoint_bundle.manifest_json.clone(),
        );
        for blob in &checkpoint_bundle.blobs {
            blobs.insert(blob.content_hash.clone(), blob.bytes.clone());
        }
        drop(blobs);

        let network: Arc<
            dyn oasis7_proto::distributed_net::DistributedNetwork<WorldError> + Send + Sync,
        > = network_impl.clone();
        let mut handle_b = NodeReplicationNetworkHandle::new(network);
        if use_timeout_dht {
            let dht: Arc<dyn DistributedDht<WorldError> + Send + Sync> =
                Arc::new(TimeoutWorldHeadDht);
            handle_b = handle_b.with_dht(dht);
        }
        let endpoint_b = ReplicationNetworkEndpoint::new(
            &handle_b,
            world_id.as_str(),
            false,
            &config_b.network_policy,
        )
        .expect("endpoint b");
        let mut replication_b =
            ReplicationRuntime::new(config_b.replication.as_ref().expect("repl b"), "node-b")
                .expect("runtime b");
        let mut engine_b = PosNodeEngine::new(&config_b).expect("engine b");
        engine_b.network_committed_height = advertised_height;
        let mut install_hook = CheckpointInstallingExecutionHook {
            installed: Vec::new(),
        };

        engine_b
            .sync_missing_replication_commits(
                &endpoint_b,
                "node-b",
                world_id.as_str(),
                Some(&mut replication_b),
                Some(&mut install_hook),
            )
            .expect("checkpoint candidate fallback after timeout");

        assert_eq!(install_hook.installed, vec![checkpoint_height]);
        assert_eq!(engine_b.committed_height, checkpoint_height);
        assert_eq!(engine_b.replication_persisted_height, checkpoint_height);
        let attempts = network_impl.attempts.lock().expect("lock attempts").clone();
        assert!(
            attempts.starts_with(&[advertised_height, checkpoint_height]),
            "expected advertised height probe before checkpoint candidate ({label}), got {attempts:?}"
        );

        let _ = fs::remove_dir_all(&dir_a);
        let _ = fs::remove_dir_all(&dir_b);
    }
}
