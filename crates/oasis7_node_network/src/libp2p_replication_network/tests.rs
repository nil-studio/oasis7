use super::*;
use oasis7_proto::distributed::DistributedErrorCode;
use oasis7_proto::distributed_dht::{PeerDeploymentMode, PeerNodeRole, PeerReachabilityClass};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

pub(super) fn wait_until(what: &str, deadline: Instant, mut condition: impl FnMut() -> bool) {
    while Instant::now() < deadline {
        if condition() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("timed out waiting for condition: {what}");
}

pub(super) fn test_peer_record(node_id: &str) -> PeerRecord {
    PeerRecord {
        peer_id: String::new(),
        node_id: node_id.to_string(),
        world_id: "world-a".to_string(),
        network_id: "world-a".to_string(),
        node_role: PeerNodeRole::FullStorage.as_str().to_string(),
        deployment_mode: PeerDeploymentMode::Private,
        reachability_class: PeerReachabilityClass::Private,
        direct_addrs: Vec::new(),
        hole_punch_addrs: Vec::new(),
        relay_addrs: Vec::new(),
        discovery_sources: vec![
            PeerDiscoverySource::StaticBootstrap,
            PeerDiscoverySource::Dht,
        ],
        capability_lanes: PeerNodeRole::FullStorage.default_capability_lanes(),
        source_operator: None,
        source_asn: None,
        published_at_ms: 0,
        ttl_ms: 60_000,
    }
}

pub(super) fn listening_addr_with_peer_id(network: &Libp2pReplicationNetwork) -> Multiaddr {
    network
        .listening_addrs()
        .into_iter()
        .find(|addr| addr.to_string().contains("127.0.0.1"))
        .expect("listener visible addr")
        .with(libp2p::multiaddr::Protocol::P2p(network.peer_id()))
}

#[test]
fn libp2p_replication_network_generates_peer_id() {
    let network = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig::default());
    assert!(!network.peer_id().to_string().is_empty());
}

#[test]
fn libp2p_replication_network_request_rejects_without_connected_peers_by_default() {
    let network = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig::default());
    let result = network.request("/aw/node/replication/ping", b"hello");
    match result.map_err(|err| err.diagnostic_source().clone()) {
        Err(WorldError::NetworkProtocolUnavailable { protocol }) => {
            assert!(protocol.contains("no connected peers"));
        }
        other => panic!("expected NetworkProtocolUnavailable, got {other:?}"),
    }
}

#[test]
fn libp2p_replication_network_request_falls_back_to_local_handler_when_enabled() {
    let network = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig {
        allow_local_handler_fallback_when_no_peers: true,
        ..Libp2pReplicationNetworkConfig::default()
    });
    network
        .register_handler(
            "/aw/node/replication/ping",
            Box::new(|payload| {
                let mut out = payload.to_vec();
                out.extend_from_slice(b"-ok");
                Ok(out)
            }),
        )
        .expect("register local handler");
    let response = network
        .request("/aw/node/replication/ping", b"hello")
        .expect("local request");
    assert_eq!(response, b"hello-ok".to_vec());
}

#[test]
fn libp2p_replication_network_request_response_between_peers() {
    let listener = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig {
        listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".parse().expect("listener addr")],
        peer_record: Some(test_peer_record("listener")),
        ..Libp2pReplicationNetworkConfig::default()
    });
    let listen_deadline = Instant::now() + Duration::from_secs(10);
    wait_until("listener bind", listen_deadline, || {
        !listener.listening_addrs().is_empty()
    });
    let dial_addr = listening_addr_with_peer_id(&listener);
    listener
        .register_handler(
            "/aw/node/replication/ping",
            Box::new(|payload| {
                let mut out = payload.to_vec();
                out.extend_from_slice(b"-pong");
                Ok(out)
            }),
        )
        .expect("register listener handler");
    let dialer = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig {
        listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".parse().expect("dialer addr")],
        bootstrap_peers: vec![dial_addr],
        ..Libp2pReplicationNetworkConfig::default()
    });
    let connect_deadline = Instant::now() + Duration::from_secs(10);
    wait_until("dialer connection", connect_deadline, || {
        !dialer.connected_peers().is_empty()
    });
    let request_deadline = Instant::now() + Duration::from_secs(10);
    let mut last_result = None;
    while Instant::now() < request_deadline {
        let result = dialer.request("/aw/node/replication/ping", b"node");
        match &result {
            Ok(payload) if *payload == b"node-pong".to_vec() => return,
            _ => {}
        }
        last_result = Some(result);
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!(
        "request response timed out: last_result={last_result:?}; dialer_snapshot={:?}; listener_snapshot={:?}; dialer_errors={:?}; listener_errors={:?}",
        dialer.debug_snapshot(),
        listener.debug_snapshot(),
        dialer.debug_errors(),
        listener.debug_errors(),
    );
}

#[test]
fn libp2p_replication_network_request_waits_for_delayed_bootstrap_connection() {
    let reserved_listener =
        TcpListener::bind("127.0.0.1:0").expect("reserve bootstrap listener port");
    let bootstrap_port = reserved_listener
        .local_addr()
        .expect("reserved bootstrap addr")
        .port();
    drop(reserved_listener);
    let bootstrap_addr = format!("/ip4/127.0.0.1/tcp/{bootstrap_port}")
        .parse()
        .expect("bootstrap addr");
    let dialer = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig {
        listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".parse().expect("dialer addr")],
        bootstrap_peers: vec![bootstrap_addr],
        ..Libp2pReplicationNetworkConfig::default()
    });
    let (start_listener_tx, start_listener_rx) = std::sync::mpsc::sync_channel::<()>(1);
    let (done_tx, done_rx) = std::sync::mpsc::sync_channel::<()>(1);
    let listener_thread = std::thread::spawn(move || {
        start_listener_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("wait to start delayed listener");
        let listener = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig {
            listen_addrs: vec![
                format!("/ip4/127.0.0.1/tcp/{bootstrap_port}")
                    .parse()
                    .expect("listener addr"),
            ],
            peer_record: Some(test_peer_record("delayed-listener")),
            ..Libp2pReplicationNetworkConfig::default()
        });
        listener
            .register_handler(
                "/aw/node/replication/ping",
                Box::new(|payload| {
                    let mut out = payload.to_vec();
                    out.extend_from_slice(b"-delayed");
                    Ok(out)
                }),
            )
            .expect("register delayed listener handler");
        let listener_deadline = Instant::now() + Duration::from_secs(10);
        wait_until(
            "delayed listener sees connected dialer",
            listener_deadline,
            || !listener.connected_peers().is_empty(),
        );
        assert_eq!(listener.connected_peers().len(), 1);
        done_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("wait for delayed request completion");
    });
    assert!(
        dialer.connected_peers().is_empty(),
        "dialer must start unconnected before delayed listener launches"
    );
    start_listener_tx
        .send(())
        .expect("release delayed listener start");
    let response = dialer
        .request("/aw/node/replication/ping", b"node")
        .expect("request should redial and wait for delayed bootstrap connection");
    assert_eq!(response, b"node-delayed".to_vec());
    assert_eq!(dialer.connected_peers().len(), 1);
    done_tx.send(()).expect("signal delayed listener shutdown");
    listener_thread
        .join()
        .expect("join delayed listener thread");
}

#[test]
fn filtered_request_peers_enforces_protocol_and_transport_cooldowns_with_last_resort_fallback() {
    let protocol = "/aw/node/replication/fetch-commit/1.0.0";
    let ping_protocol = "/aw/node/replication/ping";
    for cross_protocol in [false, true] {
        let network = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig::default());
        let observer_peer = PeerId::random();
        let sequencer_peer = PeerId::random();
        if cross_protocol {
            network.mark_peer_for_transport_retry_cooldown(observer_peer);
        } else {
            network.mark_peer_for_protocol_retry_cooldown(protocol, observer_peer);
        }
        assert_eq!(
            network.filtered_request_peers(protocol, vec![observer_peer, sequencer_peer]),
            vec![sequencer_peer]
        );
        let expected_ping = if cross_protocol {
            vec![sequencer_peer]
        } else {
            vec![observer_peer, sequencer_peer]
        };
        assert_eq!(
            network.filtered_request_peers(ping_protocol, vec![observer_peer, sequencer_peer]),
            expected_ping
        );
        assert_eq!(
            network.filtered_request_peers(protocol, vec![observer_peer]),
            vec![observer_peer]
        );
    }
}

#[test]
fn filtered_request_peers_prioritizes_higher_request_scores() {
    let network = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig::default());
    let unstable_peer = PeerId::random();
    let healthy_peer = PeerId::random();
    network.adjust_request_peer_score(unstable_peer, -50);

    let filtered = network.filtered_request_peers(
        "/aw/node/replication/fetch-commit/1.0.0",
        vec![unstable_peer, healthy_peer],
    );
    assert_eq!(filtered, vec![healthy_peer, unstable_peer]);
}

#[test]
fn filtered_request_peers_keeps_low_score_peer_as_last_resort() {
    let network = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig::default());
    let low_score_peer = PeerId::random();
    let healthy_peer = PeerId::random();
    network.adjust_request_peer_score(low_score_peer, -70);

    let filtered = network.filtered_request_peers(
        "/aw/node/replication/fetch-commit/1.0.0",
        vec![low_score_peer, healthy_peer],
    );
    assert_eq!(filtered, vec![healthy_peer, low_score_peer]);

    let filtered_last_resort = network.filtered_request_peers(
        "/aw/node/replication/fetch-commit/1.0.0",
        vec![low_score_peer],
    );
    assert_eq!(filtered_last_resort, vec![low_score_peer]);
}

#[test]
fn filtered_request_peers_skips_zero_score_peer_when_positive_candidates_exist() {
    let network = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig::default());
    let exhausted_peer = PeerId::random();
    let healthy_peer = PeerId::random();
    network.adjust_request_peer_score(exhausted_peer, -(REQUEST_PEER_DEFAULT_SCORE as i16));

    let filtered = network.filtered_request_peers(
        "/aw/node/replication/fetch-commit/1.0.0",
        vec![exhausted_peer, healthy_peer],
    );
    assert_eq!(filtered, vec![healthy_peer]);

    let filtered_last_resort = network.filtered_request_peers(
        "/aw/node/replication/fetch-commit/1.0.0",
        vec![exhausted_peer],
    );
    assert_eq!(filtered_last_resort, vec![exhausted_peer]);
}

#[test]
fn filtered_request_peers_retries_protocol_and_transport_cooldown_peers_after_retry_window() {
    let protocol = "/aw/node/replication/fetch-commit/1.0.0";
    for transport_scope in [false, true] {
        let network = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig {
            protocol_retry_cooldown_after: Duration::from_secs(60),
            ..Libp2pReplicationNetworkConfig::default()
        });
        let cooled_peer = PeerId::random();
        let healthy_peer = PeerId::random();
        let candidates = vec![cooled_peer, healthy_peer];
        if transport_scope {
            network.mark_peer_for_transport_retry_cooldown(cooled_peer);
        } else {
            network.mark_peer_for_protocol_retry_cooldown(protocol, cooled_peer);
        }
        assert_eq!(
            network.filtered_request_peers(protocol, candidates.clone()),
            vec![healthy_peer]
        );
        if transport_scope {
            *network
                .transport_retry_cooldown_peers
                .lock()
                .expect("lock transport cooldowns")
                .get_mut(&cooled_peer)
                .expect("tracked peer") = Instant::now();
        } else {
            *network
                .protocol_retry_cooldown_peers
                .lock()
                .expect("lock protocol cooldowns")
                .get_mut(protocol)
                .expect("tracked protocol")
                .get_mut(&cooled_peer)
                .expect("tracked peer") = Instant::now();
        }
        assert_eq!(
            network.filtered_request_peers(protocol, candidates.clone()),
            candidates
        );
    }
}

#[test]
fn libp2p_replication_network_request_round_robins_across_connected_peers() {
    let listener_a = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig {
        listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".parse().expect("listener a addr")],
        peer_record: Some(test_peer_record("listener-a")),
        ..Libp2pReplicationNetworkConfig::default()
    });
    let listener_b = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig {
        listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".parse().expect("listener b addr")],
        peer_record: Some(test_peer_record("listener-b")),
        ..Libp2pReplicationNetworkConfig::default()
    });
    let listen_deadline = Instant::now() + Duration::from_secs(10);
    wait_until("listener a bind", listen_deadline, || {
        !listener_a.listening_addrs().is_empty()
    });
    wait_until("listener b bind", listen_deadline, || {
        !listener_b.listening_addrs().is_empty()
    });

    listener_a
        .register_handler(
            "/aw/node/replication/ping",
            Box::new(|payload| {
                let mut out = payload.to_vec();
                out.extend_from_slice(b"-a");
                Ok(out)
            }),
        )
        .expect("register listener a handler");
    listener_b
        .register_handler(
            "/aw/node/replication/ping",
            Box::new(|payload| {
                let mut out = payload.to_vec();
                out.extend_from_slice(b"-b");
                Ok(out)
            }),
        )
        .expect("register listener b handler");

    let dialer = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig {
        listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".parse().expect("dialer addr")],
        bootstrap_peers: vec![
            listening_addr_with_peer_id(&listener_a),
            listening_addr_with_peer_id(&listener_b),
        ],
        ..Libp2pReplicationNetworkConfig::default()
    });
    let connect_deadline = Instant::now() + Duration::from_secs(10);
    wait_until("dialer connects to two peers", connect_deadline, || {
        dialer.connected_peers().len() >= 2
    });

    let request_deadline = Instant::now() + Duration::from_secs(3);
    let mut responses = Vec::new();
    while Instant::now() < request_deadline {
        let reply = dialer
            .request("/aw/node/replication/ping", b"node")
            .expect("round-robin request");
        if !responses.contains(&reply) {
            responses.push(reply);
        }
        if responses.len() == 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }

    responses.sort();
    assert_eq!(
        responses,
        vec![b"node-a".to_vec(), b"node-b".to_vec()],
        "expected repeated requests to cover both connected peers"
    );
}

#[test]
fn libp2p_replication_network_request_retries_next_peer_when_remote_handler_fails() {
    let listener_fail = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig {
        listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".parse().expect("listener fail addr")],
        peer_record: Some(test_peer_record("listener-fail")),
        ..Libp2pReplicationNetworkConfig::default()
    });
    let listener_ok = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig {
        listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".parse().expect("listener ok addr")],
        peer_record: Some(test_peer_record("listener-ok")),
        ..Libp2pReplicationNetworkConfig::default()
    });
    let listen_deadline = Instant::now() + Duration::from_secs(10);
    wait_until("listener fail bind", listen_deadline, || {
        !listener_fail.listening_addrs().is_empty()
    });
    wait_until("listener ok bind", listen_deadline, || {
        !listener_ok.listening_addrs().is_empty()
    });

    listener_fail
        .register_handler(
            "/aw/node/replication/ping",
            Box::new(|_payload| {
                Err(WorldError::NetworkRequestFailed {
                    code: DistributedErrorCode::ErrUnsupported,
                    message: "forced failure".to_string(),
                    retryable: false,
                })
            }),
        )
        .expect("register listener fail handler");
    listener_ok
        .register_handler(
            "/aw/node/replication/ping",
            Box::new(|payload| {
                let mut out = payload.to_vec();
                out.extend_from_slice(b"-ok");
                Ok(out)
            }),
        )
        .expect("register listener ok handler");

    let dialer = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig {
        listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".parse().expect("dialer addr")],
        bootstrap_peers: vec![
            listening_addr_with_peer_id(&listener_fail),
            listening_addr_with_peer_id(&listener_ok),
        ],
        ..Libp2pReplicationNetworkConfig::default()
    });
    let connect_deadline = Instant::now() + Duration::from_secs(10);
    wait_until("dialer connects to two peers", connect_deadline, || {
        dialer.connected_peers().len() >= 2
    });

    let first = dialer
        .request("/aw/node/replication/ping", b"node")
        .expect("first request should succeed via retry");
    let mut second = None;
    let second_deadline = Instant::now() + Duration::from_secs(2);
    wait_until(
        "second request succeeds via retry",
        second_deadline,
        || match dialer.request("/aw/node/replication/ping", b"node") {
            Ok(reply) => {
                second = Some(reply);
                true
            }
            Err(_) => false,
        },
    );
    let second = second.expect("second request should eventually succeed via retry");

    assert_eq!(first, b"node-ok".to_vec());
    assert_eq!(second, b"node-ok".to_vec());
}

#[test]
fn libp2p_replication_network_retries_previously_cooled_down_single_peer_after_retry_window() {
    let listener = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig {
        listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".parse().expect("listener addr")],
        peer_record: Some(test_peer_record("listener-not-found")),
        ..Libp2pReplicationNetworkConfig::default()
    });
    let listen_deadline = Instant::now() + Duration::from_secs(10);
    wait_until("listener bind", listen_deadline, || {
        !listener.listening_addrs().is_empty()
    });

    listener
        .register_handler(
            "/aw/node/replication/ping",
            Box::new(move |payload| {
                let mut out = payload.to_vec();
                out.extend_from_slice(b"-recovered");
                Ok(out)
            }),
        )
        .expect("register listener handler");

    let dialer = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig {
        listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".parse().expect("dialer addr")],
        bootstrap_peers: vec![listening_addr_with_peer_id(&listener)],
        protocol_retry_cooldown_after: Duration::from_millis(40),
        ..Libp2pReplicationNetworkConfig::default()
    });
    let connect_deadline = Instant::now() + Duration::from_secs(10);
    wait_until("dialer connection", connect_deadline, || {
        !dialer.connected_peers().is_empty()
    });

    let listener_peer_id = listener.peer_id();
    dialer.mark_peer_for_protocol_retry_cooldown("/aw/node/replication/ping", listener_peer_id);

    let immediate_retry = dialer.request("/aw/node/replication/ping", b"node");
    if let Ok(payload) = &immediate_retry {
        assert_eq!(payload, &b"node-recovered".to_vec());
    } else {
        assert!(matches!(
            immediate_retry,
            Err(WorldError::NetworkProtocolUnavailable { .. })
        ));
    }

    std::thread::sleep(Duration::from_millis(80));

    let recovered = dialer
        .request("/aw/node/replication/ping", b"node")
        .expect("request after retry window");
    assert_eq!(recovered, b"node-recovered".to_vec());
}

#[test]
fn libp2p_replication_network_does_not_quarantine_not_found_response_as_unsupported() {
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
                    code: DistributedErrorCode::ErrNotFound,
                    message: "missing content".to_string(),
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

    let first = dialer.request("/aw/node/replication/ping", b"node");
    assert!(matches!(
        first.as_ref().map_err(|err| err.diagnostic_source()),
        Err(WorldError::NetworkRequestFailed {
            code: DistributedErrorCode::ErrNotFound,
            ..
        })
    ));

    let second = dialer.request("/aw/node/replication/ping", b"node");
    assert!(matches!(
        second.as_ref().map_err(|err| err.diagnostic_source()),
        Err(WorldError::NetworkRequestFailed {
            code: DistributedErrorCode::ErrNotFound,
            ..
        })
    ));
}

#[path = "retry_cooldown_and_peer_exchange_tests.rs"]
mod retry_cooldown_and_peer_exchange_tests;
