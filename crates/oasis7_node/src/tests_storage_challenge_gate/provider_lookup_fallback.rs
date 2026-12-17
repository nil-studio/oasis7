use super::*;

struct SeededStorageChallengeWorld {
    dir: PathBuf,
    world_id: String,
    signer_seed: u8,
    pos_config: NodePosConfig,
    replication: super::replication::ReplicationRuntime,
}

impl Drop for SeededStorageChallengeWorld {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn seed_storage_challenge_world(tag: &str, signer_seed: u8) -> SeededStorageChallengeWorld {
    let dir = temp_dir(&format!("challenge-gate-{tag}"));
    let world_id = format!("world-challenge-{tag}");
    let pos_config = signed_pos_config_with_signer_seeds(
        vec![PosValidator {
            validator_id: "node-a".to_string(),
            stake: 100,
        }],
        &[("node-a", signer_seed)],
    );
    let seed_config = NodeConfig::new("node-a", world_id.as_str(), NodeRole::Sequencer)
        .expect("seed config")
        .with_tick_interval(Duration::from_millis(10))
        .expect("seed tick")
        .with_pos_config(pos_config.clone())
        .expect("seed pos config")
        .with_auto_attest_all_validators(true)
        .with_replication(signed_replication_config(dir.clone(), signer_seed));
    seed_six_local_commits(&seed_config);

    let replication = super::replication::ReplicationRuntime::new(
        &signed_replication_config(dir.clone(), signer_seed),
        "node-a",
    )
    .expect("restart replication runtime");

    SeededStorageChallengeWorld {
        dir,
        world_id,
        signer_seed,
        pos_config,
        replication,
    }
}

fn load_fallback_blobs(
    world: &SeededStorageChallengeWorld,
    refs: Vec<(u64, String)>,
) -> HashMap<String, Vec<u8>> {
    let mut blobs = HashMap::new();
    for (_, content_hash) in refs {
        let blob = world
            .replication
            .load_blob_by_hash(content_hash.as_str())
            .expect("load local blob")
            .expect("blob payload");
        blobs.insert(content_hash, blob);
    }
    blobs
}

fn evaluate_seeded_storage_challenge(
    world: &SeededStorageChallengeWorld,
    network: Arc<dyn oasis7_proto::distributed_net::DistributedNetwork<WorldError> + Send + Sync>,
    dht: Arc<dyn proto_dht::DistributedDht<WorldError> + Send + Sync>,
    peer_id: &str,
    peer_height: u64,
    peer_block_hash: &str,
) -> (Result<(), NodeError>, NodeConsensusSnapshot) {
    let config = NodeConfig::new("node-a", world.world_id.as_str(), NodeRole::Sequencer)
        .expect("config")
        .with_pos_config(world.pos_config.clone())
        .expect("pos config")
        .with_replication(signed_replication_config(
            world.dir.clone(),
            world.signer_seed,
        ));
    let handle = NodeReplicationNetworkHandle::new(network)
        .with_dht(dht)
        .with_local_provider_id("node-a");
    let endpoint = ReplicationNetworkEndpoint::new(
        &handle,
        world.world_id.as_str(),
        false,
        &config.network_policy,
    )
    .expect("endpoint");
    let mut engine = PosNodeEngine::new(&config).expect("engine");
    engine.committed_height = STORAGE_GATE_NETWORK_WARMUP_HEIGHT + 8;
    engine.network_committed_height = STORAGE_GATE_NETWORK_WARMUP_HEIGHT + 8;
    engine.peer_heads.insert(
        peer_id.to_string(),
        PeerCommittedHead {
            height: peer_height,
            block_hash: peer_block_hash.to_string(),
            committed_at_ms: 1_234,
            observed_at_ms: 1_234,
            execution_block_hash: None,
            execution_state_root: None,
            action_root: empty_action_root(),
            public_key_hex: None,
            signature_hex: None,
        },
    );

    let gate_result = engine.enforce_storage_challenge_gate(
        &world.replication,
        Some(&endpoint),
        "node-a",
        world.world_id.as_str(),
        1_234,
    );
    let snapshot =
        engine.snapshot_from_decision(&engine.idle_pending_decision().expect("decision"));
    (gate_result, snapshot)
}

#[test]
fn runtime_replication_storage_challenge_gate_recovers_via_generic_and_old_sample_fallbacks() {
    let post_warmup = STORAGE_GATE_NETWORK_WARMUP_HEIGHT + 8;

    // 1. Retryable provider-lookup failure recovers via generic fallback with matching blobs.
    {
        let seeded = seed_storage_challenge_world("provider-lookup-fallback-correct", 124);
        let refs = seeded
            .replication
            .recent_replicated_content_refs(
                seeded.world_id.as_str(),
                STORAGE_GATE_NETWORK_SAMPLES_PER_CHECK,
            )
            .expect("load recent replicated refs");
        let network_impl = Arc::new(ProviderLookupFailureGenericBlobNetwork::new(
            load_fallback_blobs(&seeded, refs),
        ));
        let (gate_result, snapshot) = evaluate_seeded_storage_challenge(
            &seeded,
            network_impl.clone(),
            Arc::new(ProviderLookupFailureDht),
            "observer-fallback-peer",
            post_warmup,
            "observer-fallback-peer-head",
        );
        assert!(
            gate_result.is_ok(),
            "provider lookup fallback correct blob should satisfy storage challenge: {gate_result:?}"
        );
        assert!(network_impl.generic_attempts() > 0);
        assert_eq!(snapshot.storage_challenge_network_degraded_height, None);
        assert_eq!(snapshot.storage_challenge_network_degraded_reason, None);
    }

    // 2. Empty provider lookup recovers through bounded generic fallback (<= 1 request per sample).
    {
        let seeded = seed_storage_challenge_world("empty-provider-lookup-fallback", 126);
        let refs = seeded
            .replication
            .recent_replicated_content_refs(
                seeded.world_id.as_str(),
                STORAGE_GATE_NETWORK_SAMPLES_PER_CHECK,
            )
            .expect("load recent replicated refs");
        let network_impl = Arc::new(ProviderLookupFailureGenericBlobNetwork::new(
            load_fallback_blobs(&seeded, refs),
        ));
        let (gate_result, snapshot) = evaluate_seeded_storage_challenge(
            &seeded,
            network_impl.clone(),
            Arc::new(EmptyProviderLookupDht),
            "observer-fallback-peer",
            post_warmup,
            "observer-empty-provider-fallback-peer-head",
        );
        assert!(
            gate_result.is_ok(),
            "empty provider lookup should recover through generic fallback: {gate_result:?}"
        );
        assert!(network_impl.generic_attempts() > 0);
        assert!(network_impl.generic_attempts() <= STORAGE_GATE_NETWORK_SAMPLES_PER_CHECK);
        assert_eq!(snapshot.storage_challenge_network_degraded_height, None);
        assert_eq!(snapshot.storage_challenge_network_degraded_reason, None);
    }

    // 3. Unavailable primary samples recover through older replicated sample fallback.
    {
        let seeded = seed_storage_challenge_world("primary-unavailable-old-fallback", 129);
        let refs = seeded
            .replication
            .replicated_content_refs_from_height(
                seeded.world_id.as_str(),
                1,
                STORAGE_GATE_FALLBACK_SAMPLES_PER_CHECK,
            )
            .expect("load older replicated refs")
            .into_iter()
            .take(2)
            .collect();
        let network_impl = Arc::new(ProviderLookupFailureGenericBlobNetwork::new(
            load_fallback_blobs(&seeded, refs),
        ));
        let (gate_result, snapshot) = evaluate_seeded_storage_challenge(
            &seeded,
            network_impl.clone(),
            Arc::new(EmptyProviderLookupDht),
            "observer-old-fallback-peer",
            post_warmup,
            "observer-old-fallback-peer-head",
        );
        assert!(
            gate_result.is_ok(),
            "unavailable primary samples should recover through old-sample fallback: {gate_result:?}"
        );
        assert!(network_impl.generic_attempts() >= 3);
        assert_eq!(snapshot.storage_challenge_network_degraded_height, None);
        assert_eq!(snapshot.storage_challenge_network_degraded_reason, None);
    }
}

#[test]
fn runtime_replication_storage_challenge_gate_degrades_observable_provider_lookup_fallbacks() {
    let post_warmup = STORAGE_GATE_NETWORK_WARMUP_HEIGHT + 8;

    // 1. Retryable provider-lookup failure + wrong connected-peer fallback blob degrades without blocking.
    {
        let seeded = seed_storage_challenge_world("provider-lookup-fallback-wrong", 121);
        let network_impl = Arc::new(ProviderLookupFailureConnectedPeerTrapNetwork::new());
        let (gate_result, snapshot) = evaluate_seeded_storage_challenge(
            &seeded,
            network_impl.clone(),
            Arc::new(ProviderLookupFailureDht),
            "observer-light-peer",
            1,
            "observer-light-peer-head",
        );
        assert!(
            gate_result.is_ok(),
            "provider lookup fallback wrong blob should degrade, not hard-block consensus: {gate_result:?}"
        );
        assert!(network_impl.connected_peer_provider_attempts() > 0);
        assert!(
            snapshot
                .storage_challenge_network_degraded_reason
                .as_deref()
                .is_some_and(|reason| {
                    reason.contains("provider lookup failed")
                        && reason.contains("fallback blob hash mismatch")
                }),
            "expected provider lookup failure and fallback mismatch degraded reason, got {:?}",
            snapshot.storage_challenge_network_degraded_reason
        );
    }

    // 2. Empty provider lookup + generic not-found spends bounded primary/fallback attempts and degrades.
    {
        let seeded = seed_storage_challenge_world("empty-provider-lookup-not-found", 127);
        let network_impl = Arc::new(ProviderLookupFailureGenericBlobNetwork::new(HashMap::new()));
        let (gate_result, snapshot) = evaluate_seeded_storage_challenge(
            &seeded,
            network_impl.clone(),
            Arc::new(EmptyProviderLookupDht),
            "observer-fallback-peer",
            post_warmup,
            "observer-empty-provider-not-found-peer-head",
        );
        assert!(
            gate_result.is_ok(),
            "empty provider lookup generic not-found should degrade, not hard-block: {gate_result:?}"
        );
        assert_eq!(
            network_impl.generic_attempts(),
            STORAGE_GATE_NETWORK_SAMPLES_PER_CHECK + STORAGE_GATE_FALLBACK_SAMPLES_PER_CHECK
        );
        assert_eq!(
            snapshot.storage_challenge_network_degraded_height,
            Some(post_warmup)
        );
        assert!(
            snapshot
                .storage_challenge_network_degraded_reason
                .as_deref()
                .is_some_and(|reason| reason.contains("network blob not found")),
            "expected generic not-found degraded reason, got {:?}",
            snapshot.storage_challenge_network_degraded_reason
        );
    }
}

#[test]
fn runtime_replication_storage_challenge_gate_empty_provider_lookup_wrong_generic_blob_hard_fails()
{
    let seeded = seed_storage_challenge_world("empty-provider-lookup-wrong-blob", 128);
    let network_impl = Arc::new(ProviderRouteFailureGenericTrapNetwork::new());
    let (gate_result, snapshot) = evaluate_seeded_storage_challenge(
        &seeded,
        network_impl.clone(),
        Arc::new(EmptyProviderLookupDht),
        "observer-fallback-peer",
        STORAGE_GATE_NETWORK_WARMUP_HEIGHT + 8,
        "observer-empty-provider-wrong-blob-peer-head",
    );

    assert!(
        matches!(gate_result, Err(NodeError::Consensus { .. })),
        "wrong blob from empty-provider generic fallback must hard-fail: {gate_result:?}"
    );
    assert_eq!(
        network_impl.generic_attempts(),
        1,
        "wrong generic blob should stop after the first hard-failure sample"
    );
    assert!(
        format!("{gate_result:?}").contains("network blob hash mismatch"),
        "expected wrong generic blob to remain a hard mismatch, got {gate_result:?}"
    );
    assert_eq!(snapshot.storage_challenge_network_degraded_reason, None);
}

#[test]
fn runtime_replication_storage_challenge_gate_provider_lookup_timeout_fallback_local_corruption_hard_fails()
 {
    let seeded = seed_storage_challenge_world("provider-lookup-fallback-local-corrupt", 125);
    let refs = seeded
        .replication
        .recent_replicated_content_refs(
            seeded.world_id.as_str(),
            STORAGE_GATE_NETWORK_SAMPLES_PER_CHECK,
        )
        .expect("load recent replicated refs");
    let fallback_blobs = load_fallback_blobs(&seeded, refs);
    let store = LocalCasStore::new(seeded.dir.join("store"));
    for entry in fs::read_dir(store.blobs_dir()).expect("list blobs") {
        let entry = entry.expect("blob entry");
        if entry.file_type().expect("blob type").is_file() {
            fs::write(entry.path(), b"tampered-local-blob").expect("tamper blob");
        }
    }

    let network_impl = Arc::new(ProviderLookupFailureGenericBlobNetwork::new(fallback_blobs));
    let (gate_result, _) = evaluate_seeded_storage_challenge(
        &seeded,
        network_impl,
        Arc::new(ProviderLookupFailureDht),
        "observer-fallback-peer",
        STORAGE_GATE_NETWORK_WARMUP_HEIGHT + 8,
        "observer-fallback-peer-head",
    );

    gate_result.expect_err("local CAS corruption should hard-fail");
}
