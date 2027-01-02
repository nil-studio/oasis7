use super::peer_manager::{
    PeerManagerHealthIssue, PeerManagerHealthStatus, PeerManagerPeerHealth, PeerManagerPolicy,
};
use super::peer_record::sign_peer_record;
use super::runtime_loop::{peer_requires_active_quarantine, refresh_peer_manager_healths};
use super::transport_paths::{
    PeerReachabilityContract, TransportMuxer, TransportPath, TransportPathKind, TransportSecurity,
    TransportSessionFlavor, active_transport_path_from_endpoint, peer_record_transport_paths,
    select_preferred_transport_path, sync_known_transport_paths,
};
use super::utils::push_bounded_vec;
use super::*;
use crate::util::to_canonical_cbor;
use libp2p::kad::RecordKey;
use oasis7_proto::distributed_dht::{PeerDeploymentMode, PeerNodeRole};
use oasis7_proto::distributed_net::DistributedNetwork as _;
use oasis7_proto::distributed_net::NetworkLane;
use std::time::{Duration, Instant};

#[path = "tests/active_set_candidate_tests.rs"]
mod active_set_candidate_tests;
mod admissible_request_peers_tests;
mod dht_query_tests;
mod discovery_dial_tests;
mod discovery_observation_flow_tests;
mod discovery_peer_record_failure_tests;
mod discovery_peer_record_tests;
mod discovery_work_budget_tests;
mod peer_health_refresh_tests;
mod peer_manager_observer_tests;
mod peer_record_admission_budget_tests;
mod peer_record_lifecycle_tests;
mod peer_record_receiver_floor_tests;
mod peer_record_receiver_transport_tests;
mod peer_record_tests;
mod peer_record_tombstone_startup_tests;
mod quic_inbound_admission;
mod quic_outbound_admission;
mod rendezvous_trigger_tests;
mod rendezvous_ttl_tests;
mod request_peer_filter_tests;
mod response_worker_tests;
mod subscribe_ack_tests;
mod transport_path_refresh_tests;
mod transport_path_tests;

#[path = "transport_retry_tests.rs"]
mod transport_retry_tests;

pub(super) fn test_peer_health(
    peer_id: PeerId,
    status: PeerManagerHealthStatus,
    issues: Vec<PeerManagerHealthIssue>,
    active_path_kind: Option<&str>,
) -> PeerManagerPeerHealth {
    PeerManagerPeerHealth {
        peer_id: peer_id.to_string(),
        status,
        issues,
        discovery_sources: Vec::new(),
        active_path_kind: active_path_kind.map(str::to_string),
        source_operator: None,
        source_asn: None,
    }
}

pub(super) fn signed_discovery_peer_record(
    keypair: &Keypair,
    discovery_sources: Vec<crate::dht::PeerDiscoverySource>,
    published_at_ms: i64,
) -> SignedPeerRecord {
    let peer_id = PeerId::from(keypair.public());
    sign_peer_record(
        &PeerRecord {
            direct_addrs: vec!["/ip4/127.0.0.1/udp/4103/quic-v1".to_string()],
            discovery_sources,
            ..crate::base_peer_record(
                peer_id.to_string(),
                format!("node-{peer_id}"),
                "world-a".to_string(),
                "network-a".to_string(),
                published_at_ms,
            )
        },
        keypair,
    )
    .expect("sign discovery peer record")
}

pub(super) fn signed_test_peer_record(
    keypair: &Keypair,
    peer_id: PeerId,
    direct_addrs: &[&str],
    hole_punch_addrs: &[&str],
    relay_addrs: &[&str],
    published_at_ms: i64,
) -> SignedPeerRecord {
    sign_peer_record(
        &PeerRecord {
            direct_addrs: direct_addrs
                .iter()
                .map(|addr| (*addr).to_string())
                .collect(),
            hole_punch_addrs: hole_punch_addrs
                .iter()
                .map(|addr| (*addr).to_string())
                .collect(),
            relay_addrs: relay_addrs.iter().map(|addr| (*addr).to_string()).collect(),
            ..crate::base_peer_record(
                peer_id.to_string(),
                "node-a".to_string(),
                "world-a".to_string(),
                "network-a".to_string(),
                published_at_ms,
            )
        },
        keypair,
    )
    .expect("sign peer record")
}

fn insert_active_endpoint(
    active_transport_paths: &mut HashMap<PeerId, TransportPath>,
    peer_id: PeerId,
    endpoint: &str,
) {
    active_transport_paths.insert(
        peer_id,
        active_transport_path_from_endpoint(
            &HashMap::new(),
            peer_id,
            &endpoint.parse().expect("valid endpoint multiaddr"),
        ),
    );
}

fn has_missing_peer_record_issue(health: &PeerManagerPeerHealth) -> bool {
    health
        .issues
        .contains(&PeerManagerHealthIssue::MissingPeerRecord)
}

#[test]
fn republish_interval_gate() {
    assert!(!should_republish(100, 150, 100));
    assert!(should_republish(100, 200, 100));
    assert!(should_republish(100, 201, 100));
    assert!(!should_republish(100, 200, 0));
}

#[test]
fn push_bounded_vec_keeps_recent_window() {
    let mut values = vec![1_u64, 2, 3];
    push_bounded_vec(&mut values, 4, 3);
    assert_eq!(values, vec![2, 3, 4]);

    push_bounded_vec(&mut values, 5, 1);
    assert_eq!(values, vec![5]);
}

#[test]
fn peer_requires_active_quarantine_skips_missing_peer_record_block() {
    let active_peer = PeerId::random();
    let suspect_peer = PeerId::random();
    let blocked_peer = PeerId::random();
    let missing_record_peer = PeerId::random();
    let healths = HashMap::from([
        (
            active_peer,
            test_peer_health(
                active_peer,
                PeerManagerHealthStatus::Active,
                Vec::new(),
                Some("direct"),
            ),
        ),
        (
            suspect_peer,
            test_peer_health(
                suspect_peer,
                PeerManagerHealthStatus::Suspect,
                Vec::new(),
                Some("relay_reserved"),
            ),
        ),
        (
            blocked_peer,
            test_peer_health(
                blocked_peer,
                PeerManagerHealthStatus::Blocked,
                vec![PeerManagerHealthIssue::RelayBudgetExceeded {
                    relayed_active_peers: 3,
                    active_peer_count: 4,
                    limit_per_mille: 500,
                }],
                None,
            ),
        ),
        (
            missing_record_peer,
            test_peer_health(
                missing_record_peer,
                PeerManagerHealthStatus::Blocked,
                vec![PeerManagerHealthIssue::MissingPeerRecord],
                Some("direct"),
            ),
        ),
    ]);

    assert!(!peer_requires_active_quarantine(active_peer, &healths));
    assert!(peer_requires_active_quarantine(suspect_peer, &healths));
    assert!(peer_requires_active_quarantine(blocked_peer, &healths));
    assert!(!peer_requires_active_quarantine(
        missing_record_peer,
        &healths
    ));
}

#[test]
fn collect_quarantined_active_peers_only_returns_quarantined_active_set() {
    let active_peer = PeerId::random();
    let suspect_peer = PeerId::random();
    let blocked_peer = PeerId::random();
    let inactive_blocked_peer = PeerId::random();
    let mut active_transport_paths = HashMap::new();
    insert_active_endpoint(
        &mut active_transport_paths,
        active_peer,
        "/ip4/127.0.0.1/udp/4103/quic-v1",
    );
    insert_active_endpoint(
        &mut active_transport_paths,
        suspect_peer,
        &format!(
            "/dns4/relay.example/tcp/443/p2p/{}/p2p-circuit",
            PeerId::random()
        ),
    );
    insert_active_endpoint(
        &mut active_transport_paths,
        blocked_peer,
        "/ip4/127.0.0.2/udp/4104/quic-v1",
    );
    let healths = HashMap::from([
        (
            active_peer,
            test_peer_health(
                active_peer,
                PeerManagerHealthStatus::Active,
                Vec::new(),
                Some("direct"),
            ),
        ),
        (
            suspect_peer,
            test_peer_health(
                suspect_peer,
                PeerManagerHealthStatus::Suspect,
                Vec::new(),
                Some("relay_reserved"),
            ),
        ),
        (
            blocked_peer,
            test_peer_health(
                blocked_peer,
                PeerManagerHealthStatus::Blocked,
                vec![PeerManagerHealthIssue::RelayBudgetExceeded {
                    relayed_active_peers: 3,
                    active_peer_count: 4,
                    limit_per_mille: 500,
                }],
                Some("direct"),
            ),
        ),
        (
            inactive_blocked_peer,
            test_peer_health(
                inactive_blocked_peer,
                PeerManagerHealthStatus::Blocked,
                Vec::new(),
                None,
            ),
        ),
    ]);

    let mut quarantined = collect_quarantined_active_peers(&active_transport_paths, &healths);
    quarantined.sort_unstable_by_key(|peer| peer.to_string());

    let mut expected = vec![blocked_peer, suspect_peer];
    expected.sort_unstable_by_key(|peer| peer.to_string());
    assert_eq!(quarantined, expected);
}

#[test]
fn admitted_active_transport_paths_excludes_non_active_peers_from_health_recompute() {
    let active_peer = PeerId::random();
    let suspect_peer = PeerId::random();
    let missing_record_peer = PeerId::random();
    let mut active_transport_paths = HashMap::new();
    insert_active_endpoint(
        &mut active_transport_paths,
        active_peer,
        "/ip4/127.0.0.1/udp/4103/quic-v1",
    );
    insert_active_endpoint(
        &mut active_transport_paths,
        suspect_peer,
        "/ip4/127.0.0.2/udp/4104/quic-v1",
    );
    insert_active_endpoint(
        &mut active_transport_paths,
        missing_record_peer,
        "/ip4/127.0.0.3/udp/4105/quic-v1",
    );
    let healths = HashMap::from([
        (
            active_peer,
            test_peer_health(
                active_peer,
                PeerManagerHealthStatus::Active,
                Vec::new(),
                Some("direct"),
            ),
        ),
        (
            suspect_peer,
            test_peer_health(
                suspect_peer,
                PeerManagerHealthStatus::Suspect,
                Vec::new(),
                Some("direct"),
            ),
        ),
        (
            missing_record_peer,
            test_peer_health(
                missing_record_peer,
                PeerManagerHealthStatus::Blocked,
                vec![PeerManagerHealthIssue::MissingPeerRecord],
                Some("direct"),
            ),
        ),
    ]);

    let admitted = admitted_active_transport_paths(&active_transport_paths, &healths);
    let admitted_peers: HashSet<PeerId> = admitted.keys().copied().collect();
    assert_eq!(admitted_peers, HashSet::from([active_peer]));
}

#[test]
fn request_uses_swarm_connected_peers_when_snapshot_is_empty() {
    let deadline = || Instant::now() + Duration::from_secs(10);
    let listener = Libp2pNetwork::new(Libp2pNetworkConfig {
        listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".parse().expect("listen")],
        allow_loopback_external_addrs_for_testing: true,
        peer_manager_policy: PeerManagerPolicy {
            min_active_discovery_sources: 0,
            min_peer_discovery_sources: 0,
            ..PeerManagerPolicy::default()
        },
        ..Libp2pNetworkConfig::default()
    });
    crate::wait_until("listener addr", deadline(), || {
        !listener.listening_addrs().is_empty()
    });
    listener
        .register_handler(
            "/aw/test/snapshot-empty-request/1.0.0",
            Box::new(|payload| {
                let mut response = payload.to_vec();
                response.extend_from_slice(b"-ok");
                Ok(response)
            }),
        )
        .expect("register handler");

    let dial_addr = listener
        .listening_addrs()
        .into_iter()
        .find(|addr| addr.to_string().contains("127.0.0.1"))
        .expect("listener addr")
        .with(libp2p::multiaddr::Protocol::P2p(listener.peer_id()));
    let dialer = Libp2pNetwork::new(Libp2pNetworkConfig {
        listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".parse().expect("listen")],
        bootstrap_peers: vec![dial_addr],
        allow_loopback_external_addrs_for_testing: true,
        peer_manager_policy: PeerManagerPolicy {
            min_active_discovery_sources: 0,
            min_peer_discovery_sources: 0,
            ..PeerManagerPolicy::default()
        },
        ..Libp2pNetworkConfig::default()
    });
    crate::wait_until("dialer connected", deadline(), || {
        dialer.connected_peers().contains(&listener.peer_id())
    });
    dialer
        .connected_peers
        .lock()
        .expect("lock connected peers")
        .clear();

    crate::wait_until("request uses swarm connection", deadline(), || match dialer
        .request("/aw/test/snapshot-empty-request/1.0.0", b"ping")
    {
        Ok(response) => response == b"ping-ok".to_vec(),
        Err(WorldError::NetworkProtocolUnavailable { .. }) => false,
        Err(err) => panic!("unexpected request error: {err:?}"),
    });

    crate::wait_until(
        "provider request uses swarm connection",
        deadline(),
        || match dialer.request_with_providers(
            "/aw/test/snapshot-empty-request/1.0.0",
            b"provider-ping",
            &[listener.peer_id().to_string()],
        ) {
            Ok(response) => response == b"provider-ping-ok".to_vec(),
            Err(WorldError::NetworkProtocolUnavailable { .. }) => false,
            Err(err) => panic!("unexpected provider request error: {err:?}"),
        },
    );
}

#[test]
fn try_send_command_reports_queue_disconnect() {
    let (sender, receiver) = mpsc::channel(1);
    drop(receiver);
    let (response, _response_rx) = std::sync::mpsc::channel();
    let err = try_send_command(
        &sender,
        Command::Subscribe {
            topic: "topic-a".to_string(),
            response,
        },
    )
    .expect_err("send must fail once receiver is dropped");
    assert!(matches!(
        err,
        WorldError::NetworkProtocolUnavailable { ref protocol }
            if protocol.contains("disconnected")
    ));
}

#[test]
fn filter_request_peers_by_lane_enforces_capability_preference_and_unknown_fallback() {
    let make_signed = |key: &Keypair,
                       node_id: &str,
                       role: PeerNodeRole,
                       mode: PeerDeploymentMode,
                       reachability: crate::dht::PeerReachabilityClass,
                       lanes: Vec<NetworkLane>| {
        sign_peer_record(
            &PeerRecord {
                node_role: role.as_str().to_string(),
                deployment_mode: mode,
                reachability_class: reachability,
                capability_lanes: lanes,
                ..crate::base_peer_record(
                    PeerId::from(key.public()).to_string(),
                    node_id.to_string(),
                    "world-a".to_string(),
                    "network-a".to_string(),
                    now_ms(),
                )
            },
            key,
        )
        .expect("sign peer record")
    };

    let blob_peer_key = Keypair::generate_ed25519();
    let sync_only_peer_key = Keypair::generate_ed25519();
    let unknown_peer_key = Keypair::generate_ed25519();
    let blob_peer_id = PeerId::from(blob_peer_key.public());
    let sync_only_peer_id = PeerId::from(sync_only_peer_key.public());
    let unknown_peer_id = PeerId::from(unknown_peer_key.public());
    let blob_record = make_signed(
        &blob_peer_key,
        "blob-peer",
        PeerNodeRole::FullStorage,
        PeerDeploymentMode::Hybrid,
        crate::dht::PeerReachabilityClass::Hybrid,
        vec![NetworkLane::BlobState, NetworkLane::Control],
    );
    let sync_record = make_signed(
        &sync_only_peer_key,
        "sync-peer",
        PeerNodeRole::ValidatorCore,
        PeerDeploymentMode::Private,
        crate::dht::PeerReachabilityClass::Private,
        vec![NetworkLane::Sync, NetworkLane::Control],
    );

    let mut both_cache = PeerRecordCache::default();
    both_cache.insert(blob_peer_id, blob_record.clone());
    both_cache.insert(sync_only_peer_id, sync_record.clone());
    assert_eq!(
        filter_request_peers_by_lane(
            vec![sync_only_peer_id, blob_peer_id],
            "/aw/node/replication/fetch-blob/1.0.0",
            &both_cache,
        ),
        vec![blob_peer_id],
    );

    let mut blob_only_cache = PeerRecordCache::default();
    blob_only_cache.insert(blob_peer_id, blob_record);
    assert_eq!(
        filter_request_peers_by_lane(
            vec![unknown_peer_id, blob_peer_id],
            "/aw/node/replication/fetch-blob/1.0.0",
            &blob_only_cache,
        ),
        vec![blob_peer_id],
    );

    let mut sync_only_cache = PeerRecordCache::default();
    sync_only_cache.insert(sync_only_peer_id, sync_record);
    assert_eq!(
        filter_request_peers_by_lane(
            vec![sync_only_peer_id, unknown_peer_id],
            "/aw/node/replication/fetch-blob/1.0.0",
            &sync_only_cache,
        ),
        vec![unknown_peer_id],
    );
    assert!(
        filter_request_peers_by_lane(
            vec![sync_only_peer_id],
            "/aw/node/replication/fetch-blob/1.0.0",
            &sync_only_cache,
        )
        .is_empty()
    );
}

#[path = "tests/authenticated_request_tests.rs"]
mod authenticated_request_tests;
