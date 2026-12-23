#[cfg(feature = "libp2p")]
use std::time::{Duration, Instant};
#[cfg(feature = "libp2p")]
#[path = "tests_libp2p_discovery.rs"]
mod libp2p_discovery_tests;
#[cfg(feature = "libp2p")]
#[path = "tests_libp2p_helpers.rs"]
mod libp2p_test_helpers;
#[cfg(feature = "libp2p")]
#[path = "tests_libp2p_traffic.rs"]
mod libp2p_traffic_tests;
use super::*;
#[cfg(feature = "libp2p")]
use oasis7_proto::distributed_dht::DistributedDht as _;
use oasis7_proto::distributed_net::DistributedNetwork as _;

#[cfg(feature = "libp2p")]
fn wait_until(what: &str, deadline: Instant, mut condition: impl FnMut() -> bool) {
    while Instant::now() < deadline {
        if condition() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("timed out waiting for {what}");
}

#[cfg(feature = "libp2p")]
#[test]
fn libp2p_smoke_request_response_and_pubsub_work_between_peers() {
    use std::time::{Duration, Instant};

    use libp2p::Multiaddr;
    use oasis7_proto::distributed_dht::{
        PeerDeploymentMode, PeerDiscoverySource, PeerNodeRole, PeerReachabilityClass, PeerRecord,
    };

    let peer_manager_policy = PeerManagerPolicy {
        min_active_discovery_sources: 0,
        min_peer_discovery_sources: 0,
        min_active_peers_for_share_limits: 4,
        max_ipv4_subnet_active_peers: None,
        max_ipv4_subnet_share_per_mille: 1_000,
        block_ipv4_subnet_share_per_mille: 1_000,
        max_relay_domain_share_per_mille: 1_000,
        block_relay_domain_share_per_mille: 1_000,
        max_operator_share_per_mille: 1_000,
        block_operator_share_per_mille: 1_000,
        max_asn_share_per_mille: 1_000,
        block_asn_share_per_mille: 1_000,
        max_relayed_active_peer_share_per_mille: 1_000,
    };
    let peer_record = PeerRecord {
        peer_id: String::new(),
        node_id: "smoke-node".to_string(),
        world_id: "smoke-world".to_string(),
        network_id: "smoke-network".to_string(),
        node_role: PeerNodeRole::FullStorage.as_str().to_string(),
        deployment_mode: PeerDeploymentMode::Private,
        reachability_class: PeerReachabilityClass::Private,
        direct_addrs: Vec::new(),
        hole_punch_addrs: Vec::new(),
        relay_addrs: Vec::new(),
        discovery_sources: vec![PeerDiscoverySource::Dht],
        capability_lanes: PeerNodeRole::FullStorage.default_capability_lanes(),
        source_operator: None,
        source_asn: None,
        published_at_ms: 1,
        ttl_ms: 60_000,
    };

    fn wait_until(what: &str, deadline: Instant, mut condition: impl FnMut() -> bool) {
        while Instant::now() < deadline {
            if condition() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("timed out waiting for condition: {what}");
    }

    let listen_addr: Multiaddr = "/ip4/127.0.0.1/tcp/0".parse().expect("multiaddr");
    let net1 = Libp2pNetwork::new(Libp2pNetworkConfig {
        listen_addrs: vec![listen_addr],
        peer_record: Some(peer_record.clone()),
        peer_manager_policy: peer_manager_policy.clone(),
        ..Libp2pNetworkConfig::default()
    });

    let deadline = Instant::now() + Duration::from_secs(10);
    wait_until("net1 listening addrs", deadline, || {
        !net1.listening_addrs().is_empty()
    });
    let dial_addr = net1
        .listening_addrs()
        .into_iter()
        .find(|addr| addr.to_string().contains("127.0.0.1"))
        .expect("listening addr")
        .with(libp2p::multiaddr::Protocol::P2p(net1.peer_id()));

    net1.register_handler(
        "/aw/rr/1.0.0/ping",
        Box::new(|payload| {
            let mut out = payload.to_vec();
            out.extend_from_slice(b"-ok");
            Ok(out)
        }),
    )
    .expect("register handler");

    let net2 = Libp2pNetwork::new(Libp2pNetworkConfig {
        listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".parse().expect("listen")],
        bootstrap_peers: vec![dial_addr],
        peer_record: Some(peer_record),
        peer_manager_policy,
        ..Libp2pNetworkConfig::default()
    });

    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if !net2.connected_peers().is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    if net2.connected_peers().is_empty() {
        panic!(
            "timed out waiting for net2 connected peers; net2_errors={:?}; net1_errors={:?}; net1_addrs={:?}",
            net2.debug_errors(),
            net1.debug_errors(),
            net1.listening_addrs(),
        );
    }

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut last_reply = None;
    let mut last_error = None;
    while Instant::now() < deadline {
        match net2.request("/aw/rr/1.0.0/ping", b"ping") {
            Ok(reply) => {
                if reply == b"ping-ok".to_vec() {
                    last_reply = Some(reply);
                    break;
                }
                last_reply = Some(reply);
                last_error = None;
            }
            Err(WorldError::NetworkProtocolUnavailable { .. }) => {
                last_error = Some("NetworkProtocolUnavailable".to_string());
            }
            Err(err) => panic!("unexpected request error: {err:?}"),
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        last_reply,
        Some(b"ping-ok".to_vec()),
        "request/response did not converge; last_error={last_error:?}; net2_errors={:?}; net1_errors={:?}",
        net2.debug_errors(),
        net1.debug_errors(),
    );

    let sub2 = net2.subscribe("aw.smoke").expect("sub2");
    let _sub1 = net1.subscribe("aw.smoke").expect("sub1");
    // 订阅传播是异步的；只重试尚无接收 peer 的错误，发布与接收共享总预算。
    let deadline = Instant::now() + Duration::from_secs(10);
    wait_until("gossipsub publish readiness", deadline, || {
        match net1.publish("aw.smoke", b"hello") {
            Ok(()) => true,
            Err(err) => match err.diagnostic_source() {
                WorldError::NetworkProtocolUnavailable { protocol }
                    if protocol
                        == "libp2p publish failed topic=aw.smoke: NoPeersSubscribedToTopic"
                        || protocol
                            == "libp2p publish failed topic=aw.smoke: InsufficientPeers" =>
                {
                    false
                }
                _ => panic!("unexpected publish error: {err:?}"),
            },
        }
    });

    wait_until("gossipsub deliver", deadline, || {
        sub2.drain().iter().any(|msg| msg == b"hello")
    });
}

#[cfg(feature = "libp2p")]
#[test]
fn libp2p_publish_surfaces_gossipsub_failures() {
    let net = Libp2pNetwork::new(Libp2pNetworkConfig::default());
    let _sub = net.subscribe("aw.publish.fail").expect("subscribe");

    let err = net
        .publish("aw.publish.fail", b"payload")
        .expect_err("publish without peers should fail");
    match err.diagnostic_source() {
        WorldError::NetworkProtocolUnavailable { protocol } => {
            assert!(protocol.contains("libp2p publish failed topic=aw.publish.fail"));
        }
        other => panic!("unexpected publish error: {other:?}"),
    }
    assert!(
        net.published().is_empty(),
        "failed publish should not be recorded"
    );
}

#[cfg(feature = "libp2p")]
#[test]
fn libp2p_best_effort_publish_does_not_surface_gossipsub_failures() {
    let net = Libp2pNetwork::new(Libp2pNetworkConfig::default());
    let _sub = net
        .subscribe("aw.publish.best_effort_fail")
        .expect("subscribe");

    net.publish_best_effort("aw.publish.best_effort_fail", b"payload")
        .expect("best-effort publish should enqueue without waiting for gossipsub result");

    let deadline = Instant::now() + Duration::from_secs(2);
    wait_until("best-effort publish failure recorded", deadline, || {
        net.debug_errors()
            .iter()
            .any(|err| err.contains("libp2p publish failed topic=aw.publish.best_effort_fail"))
    });
    assert!(
        net.published().is_empty(),
        "failed best-effort publish should not be recorded as delivered"
    );
}

#[test]
fn core_facade_reexports_in_memory_network_and_dht() {
    let net = InMemoryNetwork::new();
    let sub = net.subscribe("aw.facade").expect("subscribe");
    net.publish("aw.facade", b"ok").expect("publish");
    assert_eq!(sub.drain(), vec![b"ok".to_vec()]);
}
