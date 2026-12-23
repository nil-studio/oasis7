use super::*;

#[test]
fn fetch_commit_not_found_retry_cooldown_is_protocol_scoped_but_connection_gaps_are_not() {
    let not_found = WorldError::NetworkRequestFailed {
        code: DistributedErrorCode::ErrNotFound,
        message: "missing content".to_string(),
        retryable: false,
    };
    assert!(peer_error_indicates_protocol_retry_cooldown(
        crate::replication::REPLICATION_FETCH_COMMIT_PROTOCOL,
        &not_found,
    ));
    assert!(!peer_error_indicates_protocol_retry_cooldown(
        "/aw/node/replication/ping",
        &not_found,
    ));

    let timeout = WorldError::NetworkProtocolUnavailable {
        protocol: "libp2p-replication outbound request failed: request failed: Timeout".to_string(),
    };
    assert!(!peer_error_indicates_protocol_retry_cooldown(
        crate::replication::REPLICATION_FETCH_COMMIT_PROTOCOL,
        &timeout,
    ));
    assert!(!peer_error_indicates_protocol_retry_cooldown(
        "/aw/node/replication/ping",
        &timeout,
    ));
    assert!(peer_error_indicates_transport_retry_cooldown(&timeout));

    let business_unsupported = WorldError::NetworkRequestFailed {
        code: DistributedErrorCode::ErrUnsupported,
        message: "forced unsupported".to_string(),
        retryable: false,
    };
    assert!(!peer_error_indicates_protocol_retry_cooldown(
        crate::replication::REPLICATION_FETCH_COMMIT_PROTOCOL,
        &business_unsupported,
    ));
}

#[test]
fn libp2p_replication_network_connection_gap_cools_peer_across_protocols() {
    let listener = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig {
        listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".parse().expect("listener addr")],
        peer_record: Some(test_peer_record("listener-cross-protocol-timeout")),
        ..Libp2pReplicationNetworkConfig::default()
    });
    let listen_deadline = Instant::now() + Duration::from_secs(10);
    wait_until("listener bind", listen_deadline, || {
        !listener.listening_addrs().is_empty()
    });

    let ping_request_count = Arc::new(AtomicUsize::new(0));
    listener
        .register_handler(
            "/aw/node/replication/ping",
            Box::new({
                let ping_request_count = Arc::clone(&ping_request_count);
                move |_payload| {
                    ping_request_count.fetch_add(1, Ordering::SeqCst);
                    Err(WorldError::NetworkProtocolUnavailable {
                        protocol:
                            "libp2p-replication outbound request failed: request failed: Timeout"
                                .to_string(),
                    })
                }
            }),
        )
        .expect("register ping listener handler");

    let fetch_commit_request_count = Arc::new(AtomicUsize::new(0));
    listener
        .register_handler(
            crate::replication::REPLICATION_FETCH_COMMIT_PROTOCOL,
            Box::new({
                let fetch_commit_request_count = Arc::clone(&fetch_commit_request_count);
                move |_payload| {
                    fetch_commit_request_count.fetch_add(1, Ordering::SeqCst);
                    Ok(b"commit-ok".to_vec())
                }
            }),
        )
        .expect("register fetch-commit listener handler");

    let dialer = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig {
        listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".parse().expect("dialer addr")],
        bootstrap_peers: vec![listening_addr_with_peer_id(&listener)],
        protocol_retry_cooldown_after: Duration::from_millis(250),
        ..Libp2pReplicationNetworkConfig::default()
    });
    let connect_deadline = Instant::now() + Duration::from_secs(10);
    wait_until("dialer connection", connect_deadline, || {
        !dialer.connected_peers().is_empty()
    });

    let first = dialer.request("/aw/node/replication/ping", b"node");
    assert!(matches!(
        first.as_ref().map_err(|err| err.diagnostic_source()),
        Err(WorldError::NetworkRequestFailed {
            code: DistributedErrorCode::ErrNotAvailable,
            ..
        })
    ));
    assert!(ping_request_count.load(Ordering::SeqCst) > 0);

    let second = dialer.request(
        crate::replication::REPLICATION_FETCH_COMMIT_PROTOCOL,
        b"node",
    );
    assert_eq!(
        second.expect("sole connected peer remains a last-resort request target"),
        b"commit-ok".to_vec()
    );
    assert_eq!(
        fetch_commit_request_count.load(Ordering::SeqCst),
        1,
        "transport cooldown should not suppress the only connected peer"
    );

    std::thread::sleep(Duration::from_millis(300));

    let third = dialer
        .request(
            crate::replication::REPLICATION_FETCH_COMMIT_PROTOCOL,
            b"node",
        )
        .expect("fetch commit should recover after transport cooldown");
    assert_eq!(third, b"commit-ok".to_vec());
    assert_eq!(fetch_commit_request_count.load(Ordering::SeqCst), 2);
}

#[test]
fn libp2p_replication_network_fetch_commit_not_found_keeps_single_peer_as_last_resort() {
    let listener = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig {
        listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".parse().expect("listener addr")],
        peer_record: Some(test_peer_record("listener-fetch-commit-not-found")),
        ..Libp2pReplicationNetworkConfig::default()
    });
    let listen_deadline = Instant::now() + Duration::from_secs(10);
    wait_until("listener bind", listen_deadline, || {
        !listener.listening_addrs().is_empty()
    });

    let request_count = Arc::new(AtomicUsize::new(0));
    listener
        .register_handler(
            crate::replication::REPLICATION_FETCH_COMMIT_PROTOCOL,
            Box::new({
                let request_count = Arc::clone(&request_count);
                move |_payload| {
                    request_count.fetch_add(1, Ordering::SeqCst);
                    Err(WorldError::NetworkRequestFailed {
                        code: DistributedErrorCode::ErrNotFound,
                        message: "missing commit".to_string(),
                        retryable: false,
                    })
                }
            }),
        )
        .expect("register listener handler");

    let dialer = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig {
        listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".parse().expect("dialer addr")],
        bootstrap_peers: vec![listening_addr_with_peer_id(&listener)],
        protocol_retry_cooldown_after: Duration::from_millis(250),
        ..Libp2pReplicationNetworkConfig::default()
    });
    let connect_deadline = Instant::now() + Duration::from_secs(10);
    wait_until("dialer connection", connect_deadline, || {
        !dialer.connected_peers().is_empty()
    });

    let first = dialer.request(
        crate::replication::REPLICATION_FETCH_COMMIT_PROTOCOL,
        b"node",
    );
    assert!(matches!(
        first.as_ref().map_err(|err| err.diagnostic_source()),
        Err(WorldError::NetworkRequestFailed {
            code: DistributedErrorCode::ErrNotFound,
            ..
        })
    ));
    assert_eq!(request_count.load(Ordering::SeqCst), 1);
    let cooldown_snapshot = dialer.debug_snapshot();
    assert!(
        cooldown_snapshot
            .protocol_retry_cooldown_peers
            .contains_key(crate::replication::REPLICATION_FETCH_COMMIT_PROTOCOL),
        "not-found should still mark the peer for protocol cooldown"
    );

    let second = dialer.request(
        crate::replication::REPLICATION_FETCH_COMMIT_PROTOCOL,
        b"node",
    );
    assert!(matches!(
        second.as_ref().map_err(|err| err.diagnostic_source()),
        Err(WorldError::NetworkRequestFailed {
            code: DistributedErrorCode::ErrNotFound,
            ..
        })
    ));
    assert_eq!(
        request_count.load(Ordering::SeqCst),
        2,
        "single cooled-down provider should remain available as a last resort"
    );

    std::thread::sleep(Duration::from_millis(300));

    let third = dialer.request(
        crate::replication::REPLICATION_FETCH_COMMIT_PROTOCOL,
        b"node",
    );
    assert!(matches!(
        third.as_ref().map_err(|err| err.diagnostic_source()),
        Err(WorldError::NetworkRequestFailed {
            code: DistributedErrorCode::ErrNotFound,
            ..
        })
    ));
    assert_eq!(request_count.load(Ordering::SeqCst), 3);
}

#[test]
fn libp2p_replication_network_connection_gap_on_ping_enters_short_cooldown() {
    let listener = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig {
        listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".parse().expect("listener addr")],
        peer_record: Some(test_peer_record("listener-ping-timeout")),
        ..Libp2pReplicationNetworkConfig::default()
    });
    let listen_deadline = Instant::now() + Duration::from_secs(10);
    wait_until("listener bind", listen_deadline, || {
        !listener.listening_addrs().is_empty()
    });

    let request_count = Arc::new(AtomicUsize::new(0));
    listener
        .register_handler(
            "/aw/node/replication/ping",
            Box::new({
                let request_count = Arc::clone(&request_count);
                move |_payload| {
                    request_count.fetch_add(1, Ordering::SeqCst);
                    Err(WorldError::NetworkProtocolUnavailable {
                        protocol:
                            "libp2p-replication outbound request failed: request failed: Timeout"
                                .to_string(),
                    })
                }
            }),
        )
        .expect("register listener handler");

    let dialer = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig {
        listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".parse().expect("dialer addr")],
        bootstrap_peers: vec![listening_addr_with_peer_id(&listener)],
        protocol_retry_cooldown_after: Duration::from_millis(250),
        ..Libp2pReplicationNetworkConfig::default()
    });
    let connect_deadline = Instant::now() + Duration::from_secs(10);
    wait_until("dialer connection", connect_deadline, || {
        !dialer.connected_peers().is_empty()
    });

    let first = dialer.request("/aw/node/replication/ping", b"node");
    assert!(matches!(
        first.as_ref().map_err(|err| err.diagnostic_source()),
        Err(WorldError::NetworkRequestFailed {
            code: DistributedErrorCode::ErrNotAvailable,
            ..
        })
    ));
    let request_count_after_first = request_count.load(Ordering::SeqCst);
    assert!(
        request_count_after_first > 0,
        "first ping request should reach the remote handler at least once"
    );

    let second = dialer.request("/aw/node/replication/ping", b"node");
    assert!(matches!(
        second.as_ref().map_err(|err| err.diagnostic_source()),
        Err(WorldError::NetworkRequestFailed {
            code: DistributedErrorCode::ErrNotAvailable,
            ..
        })
    ));
    assert!(
        request_count.load(Ordering::SeqCst) > request_count_after_first,
        "transport cooldown should not suppress the only connected peer"
    );
    let request_count_after_second = request_count.load(Ordering::SeqCst);

    std::thread::sleep(Duration::from_millis(300));

    let third = dialer.request("/aw/node/replication/ping", b"node");
    assert!(matches!(
        third.as_ref().map_err(|err| err.diagnostic_source()),
        Err(WorldError::NetworkRequestFailed {
            code: DistributedErrorCode::ErrNotAvailable,
            ..
        })
    ));
    assert!(
        request_count.load(Ordering::SeqCst) > request_count_after_second,
        "request count should grow again after the short cooldown expires"
    );
}

#[test]
fn libp2p_replication_network_caps_peer_request_by_remaining_budget() {
    let listener = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig {
        listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".parse().expect("listener addr")],
        peer_record: Some(test_peer_record("listener-slow-handler")),
        ..Libp2pReplicationNetworkConfig::default()
    });
    let listen_deadline = Instant::now() + Duration::from_secs(10);
    wait_until("listener bind", listen_deadline, || {
        !listener.listening_addrs().is_empty()
    });

    listener
        .register_handler(
            "/aw/node/replication/slow",
            Box::new(|_payload| {
                std::thread::sleep(Duration::from_millis(600));
                Ok(b"late".to_vec())
            }),
        )
        .expect("register listener handler");

    let dialer = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig {
        listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".parse().expect("dialer addr")],
        bootstrap_peers: vec![listening_addr_with_peer_id(&listener)],
        request_timeout: Duration::from_secs(5),
        request_retry_budget: Duration::from_millis(250),
        ..Libp2pReplicationNetworkConfig::default()
    });
    let connect_deadline = Instant::now() + Duration::from_secs(10);
    wait_until("dialer connection", connect_deadline, || {
        !dialer.connected_peers().is_empty()
    });

    let started_at = Instant::now();
    let result = dialer.request("/aw/node/replication/slow", b"node");
    let elapsed = started_at.elapsed();
    match result.map_err(|err| err.diagnostic_source().clone()) {
        Err(WorldError::NetworkProtocolUnavailable { protocol }) => {
            assert!(
                protocol.contains("request budget exhausted") && protocol.contains("budget_ms=250"),
                "unexpected protocol error: {protocol}"
            );
        }
        other => panic!("expected request budget exhaustion, got {other:?}"),
    }
    assert!(
        elapsed < Duration::from_millis(1_000),
        "request should be capped by the retry budget, elapsed={elapsed:?}"
    );
}

#[test]
fn retryable_connection_gap_detection_matches_request_to_peer_disconnects() {
    let err = WorldError::NetworkProtocolUnavailable {
        protocol: "libp2p-replication outbound request failed: NetworkProtocolUnavailable { protocol: \"peer 12D3KooW... is not connected for protocol /aw/node/replication/fetch-commit/1.0.0\" }".to_string(),
    };
    assert!(peer_error_indicates_retryable_connection_gap(&err));

    let connection_closed = WorldError::NetworkProtocolUnavailable {
        protocol: "libp2p-replication outbound request failed: request failed: ConnectionClosed"
            .to_string(),
    };
    assert!(peer_error_indicates_retryable_connection_gap(
        &connection_closed
    ));

    let legacy_remote_gap = WorldError::NetworkRequestFailed {
        code: DistributedErrorCode::ErrUnsupported,
        message: "no connected providers for protocol /aw/node/replication/fetch-commit/1.0.0"
            .to_string(),
        retryable: false,
    };
    assert!(peer_error_indicates_retryable_connection_gap(
        &legacy_remote_gap
    ));

    let admissible_gap = WorldError::NetworkProtocolUnavailable {
        protocol:
            "libp2p-replication no admissible connected peers for protocol /aw/node/replication/fetch-commit/1.0.0"
                .to_string(),
    };
    assert!(peer_error_indicates_retryable_connection_gap(
        &admissible_gap
    ));

    let healthy_provider_gap = WorldError::NetworkRequestFailed {
        code: DistributedErrorCode::ErrUnsupported,
        message:
            "no healthy connected providers for protocol /aw/node/replication/fetch-commit/1.0.0"
                .to_string(),
        retryable: false,
    };
    assert!(peer_error_indicates_retryable_connection_gap(
        &healthy_provider_gap
    ));

    let not_retryable = WorldError::NetworkProtocolUnavailable {
        protocol: "libp2p-replication handler missing: /aw/node/replication/fetch-commit/1.0.0"
            .to_string(),
    };
    assert!(!peer_error_indicates_retryable_connection_gap(
        &not_retryable
    ));
}

#[test]
fn unsupported_protocol_detection_ignores_generic_availability_failures() {
    let transient = WorldError::NetworkRequestFailed {
        code: DistributedErrorCode::ErrUnsupported,
        message: "no connected providers for protocol /aw/node/replication/fetch-commit/1.0.0"
            .to_string(),
        retryable: false,
    };
    assert!(!peer_error_indicates_unsupported_protocol(&transient));

    let missing_handler = WorldError::NetworkRequestFailed {
        code: DistributedErrorCode::ErrUnsupported,
        message: "/aw/node/replication/fetch-commit/1.0.0".to_string(),
        retryable: false,
    };
    assert!(peer_error_indicates_unsupported_protocol(&missing_handler));

    let forced_unsupported = WorldError::NetworkRequestFailed {
        code: DistributedErrorCode::ErrUnsupported,
        message: "forced unsupported".to_string(),
        retryable: false,
    };
    assert!(!peer_error_indicates_unsupported_protocol(
        &forced_unsupported
    ));

    let transient_internal = WorldError::NetworkRequestFailed {
        code: DistributedErrorCode::ErrNotAvailable,
        message: "remote temporarily unavailable".to_string(),
        retryable: true,
    };
    assert!(!peer_error_indicates_retryable_connection_gap(
        &transient_internal
    ));
}

#[test]
fn libp2p_replication_network_preserves_remote_unsupported_error_code() {
    let listener = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig {
        listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".parse().expect("listener addr")],
        peer_record: Some(test_peer_record("listener-unsupported")),
        ..Libp2pReplicationNetworkConfig::default()
    });
    let listen_deadline = Instant::now() + Duration::from_secs(10);
    wait_until("listener bind", listen_deadline, || {
        !listener.listening_addrs().is_empty()
    });

    listener
        .register_handler(
            "/aw/node/replication/ping",
            Box::new(|_payload| {
                Err(WorldError::NetworkRequestFailed {
                    code: DistributedErrorCode::ErrUnsupported,
                    message: "forced unsupported".to_string(),
                    retryable: false,
                })
            }),
        )
        .expect("register listener handler");

    let dialer = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig {
        listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".parse().expect("dialer addr")],
        bootstrap_peers: vec![listening_addr_with_peer_id(&listener)],
        protocol_retry_cooldown_after: Duration::from_millis(250),
        ..Libp2pReplicationNetworkConfig::default()
    });
    let connect_deadline = Instant::now() + Duration::from_secs(10);
    wait_until("dialer connection", connect_deadline, || {
        !dialer.connected_peers().is_empty()
    });

    let err = dialer
        .request("/aw/node/replication/ping", b"node")
        .expect_err("unsupported remote handler must bubble its code");
    assert!(matches!(
        err.diagnostic_source(),
        WorldError::NetworkRequestFailed {
            code: DistributedErrorCode::ErrUnsupported,
            ..
        }
    ));

    let facts = err.network_failure(None);
    assert_eq!(facts.origin, FailureOrigin::RemoteResponse);
    assert_eq!(facts.evidence, FailureEvidence::PeerClaim);
    assert_eq!(facts.cause, FailureCause::Rejected);
    let second_err = dialer
        .request("/aw/node/replication/ping", b"node")
        .expect_err("business unsupported must not quarantine the only peer");
    assert!(matches!(
        second_err.diagnostic_source(),
        WorldError::NetworkRequestFailed {
            code: DistributedErrorCode::ErrUnsupported,
            ..
        }
    ));
}
