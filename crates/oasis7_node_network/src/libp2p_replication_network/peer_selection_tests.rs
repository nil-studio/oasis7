use super::tests::{listening_addr_with_peer_id, test_peer_record, wait_until};
use std::time::{Duration, Instant};

use oasis7_proto::distributed::DistributedErrorCode;

use super::*;

fn peer_health(
    peer_id: PeerId,
    status: PeerManagerHealthStatus,
    issues: Vec<PeerManagerHealthIssue>,
    discovery_sources: Vec<PeerDiscoverySource>,
    active_path_kind: Option<&str>,
) -> PeerManagerPeerHealth {
    PeerManagerPeerHealth {
        peer_id: peer_id.to_string(),
        status,
        issues,
        discovery_sources,
        active_path_kind: active_path_kind.map(str::to_string),
        source_operator: None,
        source_asn: None,
    }
}

#[test]
fn connected_or_active_transport_peers_prefers_connected_snapshot() {
    let peer_a = PeerId::random();
    let peer_b = PeerId::random();
    let active_only = vec![peer_health(
        PeerId::random(),
        PeerManagerHealthStatus::Active,
        Vec::new(),
        Vec::new(),
        Some("direct"),
    )];

    let resolved =
        connected_or_active_transport_peers(vec![peer_b, peer_a], active_only.as_slice());

    let mut expected = vec![peer_a, peer_b];
    expected.sort_by_key(|peer| peer.to_string());
    assert_eq!(resolved, expected);
}

#[test]
fn connected_or_active_transport_peers_falls_back_to_active_health_peers() {
    let active_peer = PeerId::random();
    let candidate_peer = PeerId::random();
    let healths = vec![
        peer_health(
            candidate_peer,
            PeerManagerHealthStatus::Candidate,
            Vec::new(),
            vec![PeerDiscoverySource::Dht],
            None,
        ),
        peer_health(
            active_peer,
            PeerManagerHealthStatus::Active,
            Vec::new(),
            vec![PeerDiscoverySource::Dht],
            Some("direct"),
        ),
    ];

    let resolved = connected_or_active_transport_peers(Vec::new(), healths.as_slice());

    assert_eq!(resolved, vec![active_peer]);
}

#[test]
fn connected_or_active_transport_peers_excludes_blocked_peer() {
    let blocked_peer = PeerId::random();
    let active_peer = PeerId::random();
    let healths = vec![
        peer_health(
            blocked_peer,
            PeerManagerHealthStatus::Blocked,
            vec![PeerManagerHealthIssue::RelayBudgetExceeded {
                relayed_active_peers: 2,
                active_peer_count: 2,
                limit_per_mille: 500,
            }],
            vec![PeerDiscoverySource::Dht],
            Some("direct"),
        ),
        peer_health(
            active_peer,
            PeerManagerHealthStatus::Active,
            Vec::new(),
            vec![PeerDiscoverySource::Dht],
            Some("direct"),
        ),
    ];

    let resolved =
        connected_or_active_transport_peers(vec![blocked_peer, active_peer], healths.as_slice());

    assert_eq!(resolved, vec![active_peer]);
}

#[test]
fn connected_or_active_transport_peers_rejects_fully_blocked_connected_set() {
    let blocked_peer = PeerId::random();
    let healths = vec![peer_health(
        blocked_peer,
        PeerManagerHealthStatus::Blocked,
        vec![PeerManagerHealthIssue::OperatorConcentration {
            source_operator: "op-a".to_string(),
            peers_in_bucket: 2,
            active_peer_count: 2,
            limit_per_mille: 500,
        }],
        vec![PeerDiscoverySource::Dht],
        Some("direct"),
    )];

    let resolved = connected_or_active_transport_peers(vec![blocked_peer], healths.as_slice());

    assert!(resolved.is_empty());
}

#[test]
fn connected_or_active_transport_peers_prefers_known_record_peer_over_missing_record_peer() {
    let blocked_peer = PeerId::random();
    let active_peer = PeerId::random();
    let healths = vec![
        peer_health(
            blocked_peer,
            PeerManagerHealthStatus::Blocked,
            vec![
                PeerManagerHealthIssue::MissingPeerRecord,
                PeerManagerHealthIssue::InsufficientActiveDiscoverySources {
                    observed_sources: 1,
                    required_sources: 2,
                },
            ],
            vec![PeerDiscoverySource::StaticBootstrap],
            Some("direct"),
        ),
        peer_health(
            active_peer,
            PeerManagerHealthStatus::Active,
            Vec::new(),
            vec![PeerDiscoverySource::Dht],
            Some("direct"),
        ),
    ];

    let resolved =
        connected_or_active_transport_peers(vec![blocked_peer, active_peer], healths.as_slice());

    assert_eq!(resolved, vec![active_peer]);
}

#[test]
fn connected_or_active_transport_peers_falls_back_to_missing_record_peer_when_needed() {
    let blocked_peer = PeerId::random();
    let healths = vec![peer_health(
        blocked_peer,
        PeerManagerHealthStatus::Blocked,
        vec![PeerManagerHealthIssue::MissingPeerRecord],
        vec![PeerDiscoverySource::StaticBootstrap],
        Some("direct"),
    )];

    let resolved = connected_or_active_transport_peers(vec![blocked_peer], healths.as_slice());

    assert_eq!(resolved, vec![blocked_peer]);
}

#[test]
fn connected_or_active_transport_peers_falls_back_to_bootstrap_peer_while_record_exchange_is_pending()
 {
    let bootstrap_peer = PeerId::random();
    let healths = vec![peer_health(
        bootstrap_peer,
        PeerManagerHealthStatus::Blocked,
        vec![
            PeerManagerHealthIssue::MissingPeerRecord,
            PeerManagerHealthIssue::InsufficientActiveDiscoverySources {
                observed_sources: 1,
                required_sources: 2,
            },
        ],
        vec![PeerDiscoverySource::StaticBootstrap],
        Some("direct"),
    )];

    let resolved = connected_or_active_transport_peers(vec![bootstrap_peer], healths.as_slice());

    assert_eq!(resolved, vec![bootstrap_peer]);
}

#[test]
fn request_peer_score_recovers_after_stale_penalty_window() {
    let network = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig::default());
    let stale_peer = PeerId::random();
    let recent_peer = PeerId::random();
    {
        let mut scores = network
            .request_peer_scores
            .lock()
            .expect("lock request peer scores");
        scores.insert(
            stale_peer,
            RequestPeerScore {
                score: 0,
                updated_at: Instant::now()
                    - Duration::from_millis(REQUEST_PEER_SCORE_RECOVERY_AFTER_MS + 1),
            },
        );
        scores.insert(
            recent_peer,
            RequestPeerScore {
                score: 0,
                updated_at: Instant::now(),
            },
        );
    }

    assert_eq!(
        network.request_peer_score(stale_peer),
        REQUEST_PEER_DEFAULT_SCORE
    );
    assert_eq!(network.request_peer_score(recent_peer), 0);
}

#[test]
fn debug_snapshot_recovers_stale_request_peer_scores() {
    let network = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig::default());
    let stale_peer = PeerId::random();
    let recent_peer = PeerId::random();
    {
        let mut scores = network
            .request_peer_scores
            .lock()
            .expect("lock request peer scores");
        scores.insert(
            stale_peer,
            RequestPeerScore {
                score: 0,
                updated_at: Instant::now()
                    - Duration::from_millis(REQUEST_PEER_SCORE_RECOVERY_AFTER_MS + 1),
            },
        );
        scores.insert(
            recent_peer,
            RequestPeerScore {
                score: 0,
                updated_at: Instant::now(),
            },
        );
    }

    let snapshot = network.debug_snapshot();

    assert_eq!(
        snapshot
            .request_peer_scores
            .get(stale_peer.to_string().as_str()),
        Some(&REQUEST_PEER_DEFAULT_SCORE)
    );
    assert_eq!(
        snapshot
            .request_peer_scores
            .get(recent_peer.to_string().as_str()),
        Some(&0)
    );
}

#[test]
fn libp2p_replication_network_request_with_providers_honors_provider_subset() {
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

    let fail_only = dialer.request_with_providers(
        "/aw/node/replication/ping",
        b"node",
        &[listener_fail.peer_id().to_string()],
    );
    assert!(
        matches!(
            fail_only.as_ref().map_err(|err| err.diagnostic_source()),
            Err(WorldError::NetworkRequestFailed { .. })
                | Err(WorldError::NetworkProtocolUnavailable { .. })
        ),
        "expected provider-restricted request to stay on failing peer, got {fail_only:?}"
    );

    let ok_only = dialer
        .request_with_providers(
            "/aw/node/replication/ping",
            b"node",
            &[listener_ok.peer_id().to_string()],
        )
        .expect("provider-restricted request should reach ok peer");
    assert_eq!(ok_only, b"node-ok".to_vec());
}

#[test]
fn unverified_discovery_is_visible_but_does_not_hard_block_admissible_transport() {
    let peer = PeerId::random();
    let issue = PeerManagerHealthIssue::DiscoveryIndependenceUnverified;
    assert_eq!(
        replication_peer_health_issue_label(issue.clone()),
        "discovery_independence_unverified"
    );
    let health = peer_health(
        peer,
        PeerManagerHealthStatus::Suspect,
        vec![issue],
        Vec::new(),
        Some("direct"),
    );
    assert!(!peer_is_request_blocked(&health));
    assert_eq!(
        connected_or_active_transport_peers(vec![peer], &[health]),
        vec![peer]
    );
}
