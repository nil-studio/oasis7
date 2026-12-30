use super::tests::{listening_addr_with_peer_id, test_peer_record, wait_until};
use super::*;
use oasis7_proto::distributed_net::DistributedNetwork;
use std::time::{Duration, Instant};

#[test]
fn bootstrap_peer_addrs_by_peer_id_indexes_p2p_bootstrap_addrs() {
    let listener = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig {
        listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".parse().expect("listener addr")],
        peer_record: Some(test_peer_record("listener-bootstrap-index")),
        ..Libp2pReplicationNetworkConfig::default()
    });
    wait_until(
        "listener bind",
        Instant::now() + Duration::from_secs(10),
        || !listener.listening_addrs().is_empty(),
    );
    let addr = listening_addr_with_peer_id(&listener);

    let indexed = bootstrap_peer_addrs_by_peer_id(std::slice::from_ref(&addr));

    assert_eq!(indexed.get(&listener.peer_id()), Some(&addr));
}

#[test]
fn libp2p_replication_network_known_peers_includes_bootstrap_providers_before_connect() {
    let storage = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig {
        listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".parse().expect("storage addr")],
        peer_record: Some(test_peer_record("storage-bootstrap-known")),
        ..Libp2pReplicationNetworkConfig::default()
    });
    wait_until(
        "storage bind",
        Instant::now() + Duration::from_secs(10),
        || !storage.listening_addrs().is_empty(),
    );

    let observer = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig {
        listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".parse().expect("observer addr")],
        bootstrap_peers: vec![listening_addr_with_peer_id(&storage)],
        ..Libp2pReplicationNetworkConfig::default()
    });

    assert!(
        observer
            .known_peer_ids()
            .iter()
            .any(|peer_id| peer_id == &storage.peer_id().to_string()),
        "bootstrap storage provider should be visible to gap-sync peer sweeps before it is connected"
    );
    assert_eq!(
        observer.configured_static_bootstrap_peer_ids(),
        vec![storage.peer_id().to_string()],
        "static bootstrap peer IDs should retain their configured provenance"
    );
}

#[test]
fn budgeted_provider_request_waits_for_bootstrap_provider_connection() {
    let storage = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig {
        listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".parse().expect("storage addr")],
        peer_record: Some(test_peer_record("storage-budgeted-provider-cold-start")),
        ..Libp2pReplicationNetworkConfig::default()
    });
    wait_until(
        "storage bind",
        Instant::now() + Duration::from_secs(10),
        || !storage.listening_addrs().is_empty(),
    );
    storage
        .register_handler(
            crate::replication::REPLICATION_FETCH_COMMIT_PROTOCOL,
            Box::new(|_payload| Ok(b"commit-ok".to_vec())),
        )
        .expect("register fetch-commit handler");

    let observer = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig {
        listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".parse().expect("observer addr")],
        bootstrap_peers: vec![listening_addr_with_peer_id(&storage)],
        ..Libp2pReplicationNetworkConfig::default()
    });

    let response = observer
        .request_with_providers_budget(
            crate::replication::REPLICATION_FETCH_COMMIT_PROTOCOL,
            b"commit",
            &[storage.peer_id().to_string()],
            5_000,
            10_000,
        )
        .expect("cold bootstrap provider should connect within budget");

    assert_eq!(response, b"commit-ok".to_vec());
}
