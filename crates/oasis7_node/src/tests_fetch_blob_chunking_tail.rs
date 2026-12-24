use super::*;

#[test]
fn fetch_blob_chunk_progress_resumes_after_rate_limit_window_without_committing_partial_blob() {
    let world_id = "world-chunk-progress-two-invocation-resume";
    let dir = temp_dir("chunk-progress-two-invocation-resume");
    let attempts = Arc::new(Mutex::new(Vec::new()));
    let rate_limit_active = Arc::new(Mutex::new(true));
    let network = Arc::new(ChunkProgressRateLimitNetwork {
        attempts: Arc::clone(&attempts),
        connected_peer_serves_final_chunk: false,
        rate_limit_active: Arc::clone(&rate_limit_active),
        provider_a_not_found_at_or_after: Arc::new(Mutex::new(None)),
        oversized_chunk_at_offset: None,
    });
    let config = NodeConfig::new("node-b", world_id, NodeRole::Observer)
        .expect("config")
        .with_replication(signed_replication_config(dir, 50));
    let endpoint = ReplicationNetworkEndpoint::new(
        &NodeReplicationNetworkHandle::new(network),
        world_id,
        false,
        &config.network_policy,
    )
    .expect("endpoint");
    let request = super::super::replication::FetchBlobRequest {
        content_hash: "checkpoint-payload".to_string(),
        offset_bytes: None,
        limit_bytes: None,
        requester_public_key_hex: None,
        requester_signature_hex: None,
    };
    let expected_size_bytes = FETCH_BLOB_MAX_RAW_CHUNK_BYTES + 17;
    let mut progress = super::super::FetchBlobChunkProgress::default();

    let first_err = super::super::request_fetch_blob_with_route_fallback_resuming(
        &endpoint,
        world_id,
        "checkpoint-payload",
        &request,
        Some(&["provider-a".to_string()]),
        &mut progress,
        expected_size_bytes as u64,
    )
    .expect_err("the third response-window chunk is rate-limited");
    assert!(
        crate::network_bridge::replication_network_error_is_rate_limited_protocol(
            &first_err,
            super::super::replication::REPLICATION_FETCH_BLOB_PROTOCOL,
        ),
        "first invocation must return structured fetch-blob rate-limit: {first_err:?}",
    );
    assert_eq!(progress.next_offset(), (REQUEST_CHUNK_BYTES * 2) as u64);
    assert_eq!(
        attempts.lock().expect("lock attempts").as_slice(),
        &[
            ("provider-a".to_string(), 0),
            ("provider-a".to_string(), REQUEST_CHUNK_BYTES as u64),
            ("provider-a".to_string(), (REQUEST_CHUNK_BYTES * 2) as u64),
            ("provider-b".to_string(), (REQUEST_CHUNK_BYTES * 2) as u64),
        ],
        "partial bytes are progress only; they are not a complete content-addressed blob",
    );

    *rate_limit_active.lock().expect("lock rate-limit phase") = false;
    let response = super::super::request_fetch_blob_with_route_fallback_resuming(
        &endpoint,
        world_id,
        "checkpoint-payload",
        &request,
        Some(&["provider-a".to_string()]),
        &mut progress,
        expected_size_bytes as u64,
    )
    .expect("second invocation resumes after the response-budget window reset");
    assert_eq!(
        response.blob.as_ref().map(Vec::len),
        Some(expected_size_bytes)
    );
    assert_eq!(
        progress.next_offset(),
        0,
        "complete blob clears partial progress"
    );
    assert_eq!(
        attempts.lock().expect("lock attempts").as_slice(),
        &[
            ("provider-a".to_string(), 0),
            ("provider-a".to_string(), REQUEST_CHUNK_BYTES as u64),
            ("provider-a".to_string(), (REQUEST_CHUNK_BYTES * 2) as u64),
            ("provider-b".to_string(), (REQUEST_CHUNK_BYTES * 2) as u64),
            ("provider-a".to_string(), (REQUEST_CHUNK_BYTES * 2) as u64),
        ],
        "second invocation must resume at 2MiB rather than restart at zero",
    );
}

#[test]
fn fetch_blob_chunk_progress_clears_after_non_rate_terminal_response() {
    let world_id = "world-chunk-progress-non-rate-clear";
    let dir = temp_dir("chunk-progress-non-rate-clear");
    let attempts = Arc::new(Mutex::new(Vec::new()));
    let rate_limit_active = Arc::new(Mutex::new(true));
    let provider_a_not_found_at_or_after = Arc::new(Mutex::new(None));
    let network = Arc::new(ChunkProgressRateLimitNetwork {
        attempts: Arc::clone(&attempts),
        connected_peer_serves_final_chunk: false,
        rate_limit_active: Arc::clone(&rate_limit_active),
        provider_a_not_found_at_or_after: Arc::clone(&provider_a_not_found_at_or_after),
        oversized_chunk_at_offset: None,
    });
    let config = NodeConfig::new("node-b", world_id, NodeRole::Observer)
        .expect("config")
        .with_replication(signed_replication_config(dir, 51));
    let endpoint = ReplicationNetworkEndpoint::new(
        &NodeReplicationNetworkHandle::new(network),
        world_id,
        false,
        &config.network_policy,
    )
    .expect("endpoint");
    let request = super::super::replication::FetchBlobRequest {
        content_hash: "checkpoint-payload".to_string(),
        offset_bytes: None,
        limit_bytes: None,
        requester_public_key_hex: None,
        requester_signature_hex: None,
    };
    let expected_size_bytes = (FETCH_BLOB_MAX_RAW_CHUNK_BYTES + 17) as u64;
    let mut progress = super::super::FetchBlobChunkProgress::default();

    super::super::request_fetch_blob_with_route_fallback_resuming(
        &endpoint,
        world_id,
        "checkpoint-payload",
        &request,
        Some(&["provider-a".to_string()]),
        &mut progress,
        expected_size_bytes,
    )
    .expect_err("first window is rate-limited after two chunks");
    assert_eq!(progress.next_offset(), (REQUEST_CHUNK_BYTES * 2) as u64);

    *rate_limit_active.lock().expect("lock rate-limit phase") = false;
    *provider_a_not_found_at_or_after
        .lock()
        .expect("lock provider-a not-found phase") = Some((REQUEST_CHUNK_BYTES * 2) as u64);
    let not_found = super::super::request_fetch_blob_with_route_fallback_resuming(
        &endpoint,
        world_id,
        "checkpoint-payload",
        &request,
        Some(&["provider-a".to_string()]),
        &mut progress,
        expected_size_bytes,
    )
    .expect("not-found is terminal but not an engine error");
    assert!(!not_found.found);
    assert_eq!(
        progress.next_offset(),
        0,
        "terminal non-rate response clears progress"
    );
    let attempts_before_restart = attempts.lock().expect("lock attempts").len();

    *provider_a_not_found_at_or_after
        .lock()
        .expect("lock provider-a not-found phase") = None;
    super::super::request_fetch_blob_with_route_fallback_resuming(
        &endpoint,
        world_id,
        "checkpoint-payload",
        &request,
        Some(&["provider-a".to_string()]),
        &mut progress,
        expected_size_bytes,
    )
    .expect("cleared progress restarts from zero and completes");
    assert_eq!(
        attempts.lock().expect("lock attempts")[attempts_before_restart],
        ("provider-a".to_string(), 0),
        "the call after terminal cleanup must restart from offset zero",
    );
    assert_eq!(progress.next_offset(), 0);
}

#[test]
fn fetch_blob_chunk_progress_overflow_clears_before_partial_blob_can_complete() {
    let world_id = "world-chunk-progress-overflow-clear";
    let dir = temp_dir("chunk-progress-overflow-clear");
    let attempts = Arc::new(Mutex::new(Vec::new()));
    let network = Arc::new(ChunkProgressRateLimitNetwork {
        attempts: Arc::clone(&attempts),
        connected_peer_serves_final_chunk: true,
        rate_limit_active: Arc::new(Mutex::new(false)),
        provider_a_not_found_at_or_after: Arc::new(Mutex::new(None)),
        oversized_chunk_at_offset: Some((REQUEST_CHUNK_BYTES * 2) as u64),
    });
    let config = NodeConfig::new("node-b", world_id, NodeRole::Observer)
        .expect("config")
        .with_replication(signed_replication_config(dir, 52));
    let endpoint = ReplicationNetworkEndpoint::new(
        &NodeReplicationNetworkHandle::new(network),
        world_id,
        false,
        &config.network_policy,
    )
    .expect("endpoint");
    let mut progress = super::super::FetchBlobChunkProgress::default();
    let expected_size_bytes = (FETCH_BLOB_MAX_RAW_CHUNK_BYTES + 17) as u64;
    let err = super::super::request_fetch_blob_with_route_fallback_resuming(
        &endpoint,
        world_id,
        "checkpoint-payload",
        &super::super::replication::FetchBlobRequest {
            content_hash: "checkpoint-payload".to_string(),
            offset_bytes: None,
            limit_bytes: None,
            requester_public_key_hex: None,
            requester_signature_hex: None,
        },
        Some(&["provider-a".to_string()]),
        &mut progress,
        expected_size_bytes,
    )
    .expect_err("oversized range chunk must fail before it can become a complete blob");
    assert!(
        err.to_string()
            .contains("blob fetch progress exceeds expected size"),
        "expected bounded overflow signature: {err}",
    );
    assert_eq!(
        progress.next_offset(),
        0,
        "overflow clears partial progress"
    );
    assert_eq!(
        attempts.lock().expect("lock attempts").as_slice(),
        &[
            ("provider-a".to_string(), 0),
            ("provider-a".to_string(), REQUEST_CHUNK_BYTES as u64),
            ("provider-a".to_string(), (REQUEST_CHUNK_BYTES * 2) as u64),
        ],
    );
}

#[allow(clippy::type_complexity)]
fn make_connected_peer_blob_fallback_fixture(
    world_id: &str,
    dir_tag: &str,
    seed: u8,
    connected_peer_ids: &[&str],
    unsupported_provider_ids: &[&str],
) -> (
    NodeReplicationNetworkHandle,
    NodeConfig,
    super::super::replication::FetchBlobRequest,
    Arc<Mutex<usize>>,
    Arc<Mutex<Vec<Vec<String>>>>,
) {
    let generic_attempts = Arc::new(Mutex::new(0usize));
    let provider_attempts = Arc::new(Mutex::new(Vec::<Vec<String>>::new()));
    let network = Arc::new(ConnectedPeerBlobFallbackNetwork {
        blob_provider_id: "storage-peer".to_string(),
        blob: b"checkpoint-payload-from-storage".to_vec(),
        generic_attempts: Arc::clone(&generic_attempts),
        provider_attempts: Arc::clone(&provider_attempts),
        connected_peer_ids: connected_peer_ids
            .iter()
            .map(|s| (*s).to_string())
            .collect(),
        unsupported_provider_ids: unsupported_provider_ids
            .iter()
            .map(|s| (*s).to_string())
            .collect(),
    });
    let config = NodeConfig::new("node-b", world_id, NodeRole::Observer)
        .expect("config")
        .with_replication(signed_replication_config(temp_dir(dir_tag), seed));
    let request = super::super::replication::FetchBlobRequest {
        content_hash: "checkpoint-payload".to_string(),
        offset_bytes: None,
        limit_bytes: None,
        requester_public_key_hex: None,
        requester_signature_hex: None,
    };
    (
        NodeReplicationNetworkHandle::new(network),
        config,
        request,
        generic_attempts,
        provider_attempts,
    )
}

#[test]
fn fetch_blob_route_fallback_tries_connected_peers_and_skips_unsupported() {
    for (world_id, dir_tag, seed, connected, unsupported, expected_first_peer) in [
        (
            "world-blob-connected-peer-fallback",
            "blob-connected-peer-fallback-endpoint",
            42u8,
            &["sequencer-peer", "storage-peer", "sequencer-peer"][..],
            &[][..],
            "sequencer-peer",
        ),
        (
            "world-blob-connected-peer-unsupported-fallback",
            "blob-connected-peer-unsupported-fallback-endpoint",
            43u8,
            &["legacy-peer", "storage-peer"][..],
            &["legacy-peer"][..],
            "legacy-peer",
        ),
    ] {
        let (handle, config, request, generic_attempts, provider_attempts) =
            make_connected_peer_blob_fallback_fixture(
                world_id,
                dir_tag,
                seed,
                connected,
                unsupported,
            );
        let endpoint =
            ReplicationNetworkEndpoint::new(&handle, world_id, false, &config.network_policy)
                .expect("endpoint");
        let response = super::super::request_fetch_blob_with_route_fallback(
            &endpoint,
            world_id,
            "checkpoint-payload",
            &request,
            None,
        )
        .expect("fetch blob");

        assert!(response.found);
        assert_eq!(
            response.blob.as_deref(),
            Some(b"checkpoint-payload-from-storage".as_slice())
        );
        assert_eq!(*generic_attempts.lock().expect("lock generic attempts"), 1);
        assert_eq!(
            provider_attempts
                .lock()
                .expect("lock provider attempts")
                .as_slice(),
            &[
                vec![expected_first_peer.to_string()],
                vec!["storage-peer".to_string()],
            ],
        );
    }
}

#[test]
fn fetch_blob_provider_route_miss_is_strict_while_unavailable_falls_back_to_generic() {
    for (world_id, dir_tag, seed, unsupported, expect_generic_fallback) in [
        (
            "world-blob-provider-miss-strict",
            "blob-provider-miss-strict-endpoint",
            44u8,
            &[][..],
            false,
        ),
        (
            "world-blob-provider-unavailable-strict",
            "blob-provider-unavailable-strict-endpoint",
            45u8,
            &["stale-provider"][..],
            true,
        ),
    ] {
        let (handle, config, request, generic_attempts, provider_attempts) =
            make_connected_peer_blob_fallback_fixture(
                world_id,
                dir_tag,
                seed,
                &["observer-light-peer", "storage-peer"],
                unsupported,
            );
        let endpoint =
            ReplicationNetworkEndpoint::new(&handle, world_id, false, &config.network_policy)
                .expect("endpoint");
        let response = super::super::request_fetch_blob_with_storage_challenge_routes(
            &endpoint,
            world_id,
            "checkpoint-payload",
            &request,
            Some(&["stale-provider".to_string()]),
        )
        .expect("storage challenge route probe");

        assert!(!response.found);
        let generic_count = *generic_attempts.lock().expect("lock generic attempts");
        if expect_generic_fallback {
            assert!(generic_count > 0);
        } else {
            assert_eq!(generic_count, 0);
        }
        assert_eq!(
            provider_attempts
                .lock()
                .expect("lock provider attempts")
                .as_slice(),
            &[vec!["stale-provider".to_string()]],
        );
    }
}

#[test]
fn fetch_blob_storage_challenge_without_provider_lookup_does_not_probe_generic_route() {
    let world_id = "world-blob-provider-lookup-missing";
    let dir = temp_dir("blob-provider-lookup-missing-endpoint");
    let generic_attempts = Arc::new(Mutex::new(0usize));
    let provider_attempts = Arc::new(Mutex::new(Vec::<Vec<String>>::new()));
    let network = Arc::new(ConnectedPeerBlobFallbackNetwork {
        blob_provider_id: "storage-peer".to_string(),
        blob: b"checkpoint-payload-from-storage".to_vec(),
        generic_attempts: Arc::clone(&generic_attempts),
        provider_attempts: Arc::clone(&provider_attempts),
        connected_peer_ids: vec!["storage-peer".to_string()],
        unsupported_provider_ids: Vec::new(),
    });
    let config = NodeConfig::new("node-b", world_id, NodeRole::Observer)
        .expect("config")
        .with_replication(signed_replication_config(dir, 46));
    let handle = NodeReplicationNetworkHandle::new(network);
    let endpoint =
        ReplicationNetworkEndpoint::new(&handle, world_id, false, &config.network_policy)
            .expect("endpoint");
    let request = super::super::replication::FetchBlobRequest {
        content_hash: "checkpoint-payload".to_string(),
        offset_bytes: None,
        limit_bytes: None,
        requester_public_key_hex: None,
        requester_signature_hex: None,
    };

    let err = super::super::request_fetch_blob_with_storage_challenge_routes(
        &endpoint,
        world_id,
        "checkpoint-payload",
        &request,
        None,
    )
    .expect_err("storage challenge fallback requires a retryable provider route failure");

    assert!(
        should_fallback_provider_aware_replication_request(&err),
        "missing provider lookup should remain a retryable/degraded storage challenge condition: {err:?}"
    );
    assert_eq!(
        *generic_attempts.lock().expect("lock generic attempts"),
        0,
        "storage challenge should not probe generic lane when provider lookup is unavailable"
    );
    assert!(
        provider_attempts
            .lock()
            .expect("lock provider attempts")
            .is_empty(),
        "storage challenge should not invent provider attempts without a provider lookup"
    );
}

#[test]
fn fetch_blob_storage_challenge_empty_provider_routes_probe_bounded_generic_route() {
    let world_id = "world-blob-provider-empty-routes";
    let dir = temp_dir("blob-provider-empty-routes-endpoint");
    let generic_attempts = Arc::new(Mutex::new(0usize));
    let provider_attempts = Arc::new(Mutex::new(Vec::<Vec<String>>::new()));
    let network = Arc::new(ConnectedPeerBlobFallbackNetwork {
        blob_provider_id: "storage-peer".to_string(),
        blob: b"checkpoint-payload-from-storage".to_vec(),
        generic_attempts: Arc::clone(&generic_attempts),
        provider_attempts: Arc::clone(&provider_attempts),
        connected_peer_ids: vec!["storage-peer".to_string()],
        unsupported_provider_ids: Vec::new(),
    });
    let config = NodeConfig::new("node-b", world_id, NodeRole::Observer)
        .expect("config")
        .with_replication(signed_replication_config(dir, 47));
    let handle = NodeReplicationNetworkHandle::new(network);
    let endpoint =
        ReplicationNetworkEndpoint::new(&handle, world_id, false, &config.network_policy)
            .expect("endpoint");
    let request = super::super::replication::FetchBlobRequest {
        content_hash: "checkpoint-payload".to_string(),
        offset_bytes: None,
        limit_bytes: None,
        requester_public_key_hex: None,
        requester_signature_hex: None,
    };

    let provider_ids: Vec<String> = Vec::new();
    let response = super::super::request_fetch_blob_with_storage_challenge_routes(
        &endpoint,
        world_id,
        "checkpoint-payload",
        &request,
        Some(provider_ids.as_slice()),
    )
    .expect("empty DHT provider lookup should allow bounded generic recovery");

    assert!(
        !response.found,
        "generic fallback miss should remain observable as blob-not-found"
    );
    assert_eq!(
        *generic_attempts.lock().expect("lock generic attempts"),
        3,
        "storage challenge should spend only the bounded generic attempts when DHT has no non-local providers"
    );
    assert!(
        provider_attempts
            .lock()
            .expect("lock provider attempts")
            .is_empty(),
        "storage challenge should not try provider routes when DHT returns no non-local providers"
    );
}
