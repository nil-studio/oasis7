#[cfg(unix)]
use super::*;
#[cfg(unix)]
use libp2p::identity::Keypair;
#[cfg(unix)]
use libp2p::{Multiaddr, PeerId};
#[cfg(unix)]
use oasis7_proto::distributed::{DistributedErrorCode, ErrorResponse};
#[cfg(unix)]
use oasis7_proto::distributed_dht::{
    DistributedDht as _, PeerRecord, PeerRecordPublicationStateV2, PeerRecordPublicationV2,
    SignedPeerRecord,
};
#[cfg(unix)]
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(unix)]
fn config(
    keypair: &Keypair,
    peer_record: Option<PeerRecord>,
    bootstrap_peers: Vec<Multiaddr>,
    receiver_directory: Option<std::path::PathBuf>,
) -> Libp2pNetworkConfig {
    let peer_record_receiver = if let Some(directory) = receiver_directory {
        PeerRecordReceiverConfig {
            mode: PeerRecordReceiverMode::DurableCompatible,
            directory: Some(directory),
        }
    } else {
        PeerRecordReceiverConfig::default()
    };
    Libp2pNetworkConfig {
        keypair: Some(keypair.clone()),
        peer_record,
        peer_record_receiver,
        listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".parse().expect("TCP listen address")],
        bootstrap_peers,
        bootstrap_redial_interval_ms: 0,
        discovery_query_interval_ms: 0,
        republish_interval_ms: 0,
        allow_loopback_external_addrs_for_testing: true,
        request_response_timeout: Duration::from_secs(4),
        peer_manager_policy: PeerManagerPolicy {
            min_active_discovery_sources: 0,
            min_peer_discovery_sources: 0,
            ..PeerManagerPolicy::default()
        },
        ..Libp2pNetworkConfig::default()
    }
}

#[cfg(unix)]
fn tcp_peer_address(network: &Libp2pNetwork) -> Multiaddr {
    crate::wait_until(
        "TCP receiver test listener",
        Instant::now() + Duration::from_secs(10),
        || !network.listening_addrs().is_empty(),
    );
    network
        .listening_addrs()
        .into_iter()
        .next()
        .expect("TCP listener is published")
        .with(libp2p::multiaddr::Protocol::P2p(network.peer_id()))
}

#[cfg(unix)]
fn connect(network: &Libp2pNetwork, peer: PeerId) {
    crate::wait_until(
        "TCP peer connection",
        Instant::now() + Duration::from_secs(10),
        || network.connected_peers().contains(&peer),
    );
}

#[cfg(unix)]
fn open_receiver(config: &Libp2pNetworkConfig) -> Libp2pNetwork {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match Libp2pNetwork::try_new(config.clone()) {
            Ok(network) => return network,
            Err(error) if Instant::now() < deadline => {
                let message = format!("{error:?}");
                assert!(
                    message.contains("already in use"),
                    "unexpected receiver reopen failure: {message}"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => panic!("receiver lock did not release after shutdown: {error:?}"),
        }
    }
}

#[cfg(unix)]
fn signed_v2(keypair: &Keypair, sequence: u64) -> SignedPeerRecord {
    let mut record = super::signed_discovery_peer_record(
        keypair,
        vec![crate::dht::PeerDiscoverySource::Dht],
        super::now_ms(),
    )
    .record;
    record.direct_addrs.clear();
    record.ttl_ms = 300_000;
    super::super::peer_record::sign_peer_record_v2(
        &record,
        PeerRecordPublicationV2 {
            schema_version: 2,
            sequence,
            state: PeerRecordPublicationStateV2::Live,
        },
        keypair,
    )
    .expect("sign V2 test record")
}

#[cfg(unix)]
fn signed_v1(keypair: &Keypair) -> SignedPeerRecord {
    let mut record = super::signed_discovery_peer_record(
        keypair,
        vec![crate::dht::PeerDiscoverySource::Dht],
        super::now_ms(),
    )
    .record;
    record.direct_addrs.clear();
    record.ttl_ms = 300_000;
    super::super::peer_record::sign_peer_record(&record, keypair).expect("sign V1 test record")
}

#[cfg(unix)]
fn signed_tombstone(keypair: &Keypair, sequence: u64) -> SignedPeerRecord {
    let mut record = signed_v2(keypair, sequence).record;
    record.node_id = format!("withdrawn-{}", record.peer_id);
    record.direct_addrs.clear();
    record.hole_punch_addrs.clear();
    record.relay_addrs.clear();
    super::super::peer_record::sign_peer_record_v2(
        &record,
        PeerRecordPublicationV2 {
            schema_version: 2,
            sequence,
            state: PeerRecordPublicationStateV2::Tombstone,
        },
        keypair,
    )
    .expect("sign V2 tombstone")
}

#[cfg(unix)]
fn store_and_verify_source_record(source: &Libp2pNetwork, record: &SignedPeerRecord) {
    if let Err(error) = source.put_peer_record("world-a", record) {
        assert!(
            format!("{error:?}")
                .contains("kad put_record failed: the quorum failed; needed 1 peers"),
            "unexpected source DHT write failure: {error:?}"
        );
    }
    let stored = source
        .get_peer_record("world-a", &record.record.peer_id)
        .expect("read source-local Kademlia record")
        .expect("source-local Kademlia record is present");
    assert_eq!(
        stored, *record,
        "source-local DHT store must retain the exact signed record for the TCP receiver query"
    );
}

#[cfg(unix)]
fn assert_remote_record_rejected(receiver: &Libp2pNetwork, peer_id: PeerId, expected_reason: &str) {
    let error = receiver
        .get_peer_record("world-a", &peer_id.to_string())
        .expect_err("durable receiver must refuse this remote record");
    assert!(
        format!("{error:?}").contains(expected_reason),
        "unexpected rejection: {error:?}"
    );
}

#[cfg(unix)]
#[test]
fn tcp_dht_receiver_persists_v2_floor_across_restart_and_allows_higher_sequence() {
    use std::os::unix::fs::PermissionsExt;

    let physical_temp_dir =
        std::fs::canonicalize(std::env::temp_dir()).expect("resolve temporary directory");
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock")
        .as_nanos();
    let scratch = physical_temp_dir.join(format!(
        "oasis7-peer-record-receiver-transport-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir(&scratch).expect("create isolated TCP fixture directory");
    std::fs::set_permissions(&scratch, std::fs::Permissions::from_mode(0o700))
        .expect("restrict TCP fixture directory permissions");
    let receiver_directory = scratch.join("receiver");

    let source_keypair = Keypair::generate_ed25519();
    let source_peer = PeerId::from(source_keypair.public());
    let source = Libp2pNetwork::try_new(config(&source_keypair, None, Vec::new(), None))
        .expect("start TCP DHT source without a local peer-record template");
    let source_address = tcp_peer_address(&source);

    let receiver_keypair = Keypair::generate_ed25519();
    let receiver_template =
        super::signed_discovery_peer_record(&receiver_keypair, Vec::new(), super::now_ms()).record;
    let receiver_config = config(
        &receiver_keypair,
        Some(receiver_template),
        vec![source_address],
        Some(receiver_directory.clone()),
    );
    Libp2pNetwork::initialize_peer_record_receiver(&receiver_config)
        .expect("explicitly initialize durable receiver floor");

    let receiver = open_receiver(&receiver_config);
    connect(&receiver, source_peer);

    let high = signed_v2(&source_keypair, 2);
    assert_eq!(high.record.peer_id, source_peer.to_string());
    store_and_verify_source_record(&source, &high);
    let initial = receiver
        .get_peer_record("world-a", &source_peer.to_string())
        .expect("fetch V2 record over TCP Kademlia")
        .expect("first V2 record is accepted");
    assert_eq!(
        initial, high,
        "initial high sequence is admitted and returned"
    );

    drop(receiver);
    let lower = signed_v2(&source_keypair, 1);
    store_and_verify_source_record(&source, &lower);
    let receiver = open_receiver(&receiver_config);
    connect(&receiver, source_peer);
    assert_remote_record_rejected(&receiver, source_peer, "peer-record V2 sequence regressed");

    drop(receiver);
    let legacy = signed_v1(&source_keypair);
    store_and_verify_source_record(&source, &legacy);
    let receiver = open_receiver(&receiver_config);
    connect(&receiver, source_peer);
    assert_remote_record_rejected(
        &receiver,
        source_peer,
        "legacy peer record rejected after V2 floor migration",
    );

    drop(receiver);
    // The original durable replay floor remains the consumer after explicit upgrade.
    let mut receiver_config = receiver_config;
    receiver_config.peer_record_receiver.mode = PeerRecordReceiverMode::V2Only;
    // Strict reception also requires this fixture's own outgoing record to be V2.
    receiver_config.peer_record_publication_directory = Some(scratch.join("publisher"));
    Libp2pNetwork::initialize_peer_record_publication(&receiver_config)
        .expect("initialize independent V2 publisher for strict receiver startup");
    // Network shutdown may release the original receiver lock asynchronously.
    crate::wait_until(
        "receiver policy upgrade after shutdown",
        Instant::now() + Duration::from_secs(5),
        || Libp2pNetwork::upgrade_peer_record_receiver(&receiver_config).is_ok(),
    );
    let higher = signed_v2(&source_keypair, 3);
    store_and_verify_source_record(&source, &higher);
    let receiver = open_receiver(&receiver_config);
    connect(&receiver, source_peer);
    let recovered = receiver
        .get_peer_record("world-a", &source_peer.to_string())
        .expect("fetch higher V2 record after reopen")
        .expect("higher V2 sequence remains admissible");
    assert_eq!(
        recovered, higher,
        "a valid higher sequence recovers after stale and legacy records were refused"
    );

    drop(receiver);
    drop(source);
    std::thread::sleep(Duration::from_millis(100));
    std::fs::remove_dir_all(&scratch).expect("remove isolated TCP receiver fixture");

    {
        use super::super::api::install_verified_discovery_floor as install_floor;
        use super::super::durable_peer_record_publisher::DurablePeerRecordPublisher;
        use super::super::peer_record_cache::PeerRecordCache;
        use super::super::peer_record_time::DiscoveryClock;
        use super::super::receiver_floor::{PeerRecordReceiver, ReceiverAdmission};
        use std::collections::HashMap;

        let temp = tempfile::tempdir_in(&physical_temp_dir).unwrap();
        let mk_dir = |name: &str| {
            let dir = temp.path().join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
            dir
        };
        let (pub_dir, recv_dir, snap_dir) = (mk_dir("pub"), mk_dir("recv"), mk_dir("snap"));
        let (pub_key, recv_key) = (Keypair::generate_ed25519(), Keypair::generate_ed25519());
        let pub_peer = PeerId::from(pub_key.public());
        let now = super::now_ms();
        let mut pub_tpl = super::signed_discovery_peer_record(
            &pub_key,
            vec![crate::dht::PeerDiscoverySource::Dht],
            now - 100,
        )
        .record;
        pub_tpl.ttl_ms = 15_000;
        let recv_tpl = super::signed_discovery_peer_record(&recv_key, Vec::new(), now).record;
        let recv_cfg = PeerRecordReceiverConfig {
            mode: PeerRecordReceiverMode::DurableCompatible,
            directory: Some(recv_dir.clone()),
        };
        DurablePeerRecordPublisher::initialize(&pub_dir, &pub_key, &pub_tpl).unwrap();
        PeerRecordReceiver::initialize(&recv_cfg, &recv_key, &recv_tpl).unwrap();

        let pub_clock = DiscoveryClock::requiring_independent_floor();
        let mut publisher = DurablePeerRecordPublisher::open_with_clock(
            &pub_dir,
            &pub_key,
            &pub_tpl,
            pub_clock.clone(),
        )
        .unwrap();
        assert_peer_record_transport_err(
            publisher.publish_materialized(&pub_tpl),
            "publisher.publish_materialized(&pub_tpl)",
        );
        let t0 = Instant::now();
        assert_peer_record_transport_err(
            pub_clock.install_independently_verified_floor(now, now - 1, t0),
            "pub_clock .install_independently_verified_floor(now, now - 1, t0)",
        );
        pub_clock
            .install_independently_verified_floor(now, now, t0)
            .unwrap();
        let seq1 = publisher.publish_materialized(&pub_tpl).unwrap();
        let seq1_expiry = seq1.record.expires_at_ms().unwrap();
        drop(publisher);

        let receiver = PeerRecordReceiver::open(&recv_cfg, &recv_key, Some(&recv_tpl)).unwrap();
        let recv_clock = DiscoveryClock::requiring_independent_floor();
        install_floor(&recv_clock, &receiver, now, now, t0).unwrap();
        assert_eq!(
            receiver.admit_serialized(&seq1).unwrap(),
            ReceiverAdmission::Accepted
        );
        drop(receiver);
        for entry in std::fs::read_dir(&recv_dir).unwrap() {
            let entry = entry.unwrap();
            let dst = snap_dir.join(entry.file_name());
            std::fs::copy(entry.path(), &dst).unwrap();
            std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(0o600)).unwrap();
        }

        let snap_cfg = PeerRecordReceiverConfig {
            mode: PeerRecordReceiverMode::DurableCompatible,
            directory: Some(snap_dir.clone()),
        };
        let restored = PeerRecordReceiver::open(&snap_cfg, &recv_key, Some(&recv_tpl)).unwrap();
        let cold_clock = DiscoveryClock::requiring_independent_floor();
        assert_peer_record_transport_err(
            install_floor(&cold_clock, &restored, now - 1, now, Instant::now()),
            "install_floor(&cold_clock, &restored, now - 1, now, Instant::now())",
        );
        install_floor(&cold_clock, &restored, now, now, Instant::now()).unwrap();
        assert_peer_record_transport_err(
            install_floor(&cold_clock, &restored, now + 1, now + 1, Instant::now()),
            "install_floor(&cold_clock, &restored, now + 1, now + 1, Instant::now())",
        );
        assert_eq!(restored.persisted_time_floor_ms().unwrap(), Some(now));
        restored.observe_trusted_time(seq1_expiry).unwrap();
        assert_peer_record_transport_err(
            restored.admit_serialized(&seq1),
            "restored.admit_serialized(&seq1)",
        );
        assert_peer_record_transport_err(
            restored.lease_guard(&seq1),
            "restored.lease_guard(&seq1)",
        );
        drop(restored);

        let pub_cold = DiscoveryClock::requiring_independent_floor();
        let mut reopened_pub = DurablePeerRecordPublisher::open_with_clock(
            &pub_dir,
            &pub_key,
            &pub_tpl,
            pub_cold.clone(),
        )
        .unwrap();
        assert_peer_record_transport_err(
            reopened_pub.publish_materialized(&pub_tpl),
            "reopened_pub.publish_materialized(&pub_tpl)",
        );
        let now2 = super::now_ms();
        pub_cold
            .install_independently_verified_floor(now2, now2, Instant::now())
            .unwrap();
        let mut regressed = pub_tpl.clone();
        regressed.published_at_ms -= 1;
        assert_peer_record_transport_err(
            reopened_pub.publish_materialized(&regressed),
            "reopened_pub.publish_materialized(&regressed)",
        );
        drop(reopened_pub);
        let mut fresh = pub_tpl.clone();
        fresh.published_at_ms = now2;
        fresh.ttl_ms = 60_000;
        let pub_recover = DiscoveryClock::requiring_independent_floor();
        pub_recover
            .install_independently_verified_floor(now2, now2, Instant::now())
            .unwrap();
        let mut reopened_pub =
            DurablePeerRecordPublisher::open_with_clock(&pub_dir, &pub_key, &fresh, pub_recover)
                .unwrap();
        let seq2 = reopened_pub.publish_materialized(&fresh).unwrap();
        assert_eq!(seq2.publication.as_ref().unwrap().sequence, 2);
        drop(reopened_pub);

        let source = Libp2pNetwork::try_new(config(&pub_key, None, Vec::new(), None)).unwrap();
        let gated_cfg = config(
            &recv_key,
            Some(recv_tpl),
            vec![tcp_peer_address(&source)],
            Some(snap_dir),
        )
        .requiring_independent_discovery_clock_floor();
        let live_recv = open_receiver(&gated_cfg);
        connect(&live_recv, pub_peer);
        store_and_verify_source_record(&source, &seq1);
        assert_remote_record_rejected(&live_recv, pub_peer, "independent UTC floor");
        assert_peer_record_transport_err(
            live_recv.install_verified_discovery_clock_floor(now - 1),
            "live_recv .install_verified_discovery_clock_floor(now - 1)",
        );
        live_recv
            .install_verified_discovery_clock_floor(super::now_ms())
            .unwrap();
        live_recv
            .observe_peer_record_receiver_trusted_time(seq1_expiry)
            .unwrap();
        assert_remote_record_rejected(&live_recv, pub_peer, "expired");

        store_and_verify_source_record(&source, &seq2);
        assert_eq!(
            live_recv
                .get_peer_record("world-a", &pub_peer.to_string())
                .unwrap(),
            Some(seq2.clone())
        );

        let mut cache = PeerRecordCache::with_dial_policy_and_receiver(
            live_recv.discovery_clock.clone(),
            Default::default(),
            Arc::clone(&live_recv.peer_record_receiver),
        );
        let lease2 = cache
            .prepare(pub_peer, &seq2)
            .unwrap()
            .with_receiver_guard(live_recv.peer_record_receiver.lease_guard(&seq2).unwrap());
        cache.install(pub_peer, seq2.clone(), lease2);
        live_recv
            .observe_peer_record_receiver_trusted_time(seq2.record.expires_at_ms().unwrap())
            .unwrap();
        assert!(cache.get(&pub_peer).is_none());
        let path = super::super::transport_paths::peer_record_transport_paths(&seq2)
            .unwrap()
            .remove(0);
        assert!(cache.prune(&HashMap::from([(pub_peer, path)])));
        assert!(cache.session_record(&pub_peer).is_some());
    }
}

#[cfg(unix)]
#[test]
fn tcp_dht_tombstone_is_forwarded_verbatim_until_higher_live_replaces_it() {
    use std::os::unix::fs::PermissionsExt;

    let physical_temp_dir =
        std::fs::canonicalize(std::env::temp_dir()).expect("resolve temporary directory");
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock")
        .as_nanos();
    let scratch = physical_temp_dir.join(format!(
        "oasis7-peer-record-tombstone-transport-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir(&scratch).expect("create isolated TCP fixture directory");
    std::fs::set_permissions(&scratch, std::fs::Permissions::from_mode(0o700))
        .expect("restrict TCP fixture directory permissions");

    let private_directory = |name: &str| {
        let directory = scratch.join(name);
        std::fs::create_dir(&directory).expect("create durable state directory");
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))
            .expect("restrict durable state directory permissions");
        directory
    };

    let source_keypair = Keypair::generate_ed25519();
    let source_peer = PeerId::from(source_keypair.public());
    let source_template =
        super::signed_discovery_peer_record(&source_keypair, Vec::new(), super::now_ms()).record;
    let mut source_config = config(
        &source_keypair,
        Some(source_template),
        Vec::new(),
        Some(private_directory("source-receiver")),
    );
    source_config.peer_record_publication_directory = Some(private_directory("source-publisher"));
    Libp2pNetwork::initialize_peer_record_receiver(&source_config)
        .expect("initialize source durable receiver");
    Libp2pNetwork::initialize_peer_record_publication(&source_config)
        .expect("initialize source durable publisher");
    let source = Libp2pNetwork::try_new(source_config).expect("start durable TCP DHT source");
    let source_address = tcp_peer_address(&source);

    let receiver_keypair = Keypair::generate_ed25519();
    let receiver_template =
        super::signed_discovery_peer_record(&receiver_keypair, Vec::new(), super::now_ms()).record;
    let mut receiver_config = config(
        &receiver_keypair,
        Some(receiver_template),
        vec![source_address],
        Some(private_directory("receiver-floor")),
    );
    receiver_config.peer_record_publication_directory =
        Some(private_directory("receiver-publisher"));
    Libp2pNetwork::initialize_peer_record_receiver(&receiver_config)
        .expect("initialize receiver durable floor");
    Libp2pNetwork::initialize_peer_record_publication(&receiver_config)
        .expect("initialize receiver durable publisher");
    let receiver = Libp2pNetwork::try_new(receiver_config).expect("start durable TCP DHT receiver");
    connect(&receiver, source_peer);
    let receiver_address = tcp_peer_address(&receiver);

    let observer_keypair = Keypair::generate_ed25519();
    let observer = Libp2pNetwork::try_new(config(
        &observer_keypair,
        None,
        vec![receiver_address],
        None,
    ))
    .expect("start TCP observer");
    connect(&observer, receiver.peer_id());

    let high = signed_v2(&source_keypair, 2);
    store_and_verify_source_record(&source, &high);
    let initial = receiver
        .get_peer_record("world-a", &source_peer.to_string())
        .expect("fetch first signed V2 record over TCP")
        .expect("sequence 2 live record is accepted");
    assert_eq!(initial, high);

    let tombstone = signed_tombstone(&source_keypair, 3);
    store_and_verify_source_record(&source, &tombstone);
    let received_tombstone = receiver
        .get_peer_record("world-a", &source_peer.to_string())
        .expect("fetch tombstone over TCP")
        .expect("signed tombstone advances the receiver floor");
    assert_eq!(received_tombstone, tombstone);
    let forwarded_bytes = observer
        .request_to_peer(
            super::super::discovery::RR_GET_CACHED_PEER_RECORD,
            source_peer.to_string().as_bytes(),
            receiver.peer_id(),
        )
        .expect("receiver forwards its current durable tombstone over TCP");
    let forwarded: Option<SignedPeerRecord> =
        serde_cbor::from_slice(&forwarded_bytes).expect("decode forwarded tombstone");
    assert_eq!(
        forwarded,
        Some(tombstone.clone()),
        "forwarding preserves the received signature and exact sequence"
    );

    let higher_live = signed_v2(&source_keypair, 4);
    store_and_verify_source_record(&source, &higher_live);
    let recovered = receiver
        .get_peer_record("world-a", &source_peer.to_string())
        .expect("fetch higher live record over TCP")
        .expect("sequence 4 restores the live record");
    assert_eq!(recovered, higher_live);
    let no_stale_tombstone = observer.request_to_peer(
        super::super::discovery::RR_GET_CACHED_PEER_RECORD,
        source_peer.to_string().as_bytes(),
        receiver.peer_id(),
    );
    match no_stale_tombstone {
        Ok(bytes) => match super::super::discovery::decode_optional_peer_record_response(&bytes) {
            Ok(Some(forwarded)) => assert_eq!(
                forwarded, higher_live,
                "the only forwarded record after recovery must be the exact higher Live"
            ),
            Ok(None) => {
                let error: ErrorResponse =
                    serde_cbor::from_slice(&bytes).expect("decode NotFound response");
                assert_eq!(error.code, DistributedErrorCode::ErrNotFound);
                assert_eq!(
                    error.message,
                    format!("cached peer record not found for peer={source_peer}")
                );
                assert!(error.retryable);
            }
            Err(error) => panic!("unexpected post-recovery RR response: {error:?}"),
        },
        Err(error) => panic!("unexpected post-recovery transport failure: {error:?}"),
    }

    drop(observer);
    drop(receiver);
    drop(source);
    std::thread::sleep(Duration::from_millis(100));
    std::fs::remove_dir_all(&scratch).expect("remove isolated TCP tombstone fixture");
}

// Reproduce the real detached-network lifetime in an owned OS process.
// Exiting that process while persist is paused must leave evidence, never repaired by
// the upgrade command. Waiting for the writer lock proves the opposite path.
#[cfg(unix)]
#[test]
fn receiver_drop_during_persist_requires_writer_completion_before_process_exit() {
    use std::process::{Command, Stdio};
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    for drain in [false, true] {
        let directory = root.join(if drain { "drained" } else { "early" });
        std::fs::create_dir(&directory).unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "receiver_persist_shutdown_child",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("OASIS7_RECEIVER_SHUTDOWN_CHILD", &directory)
            .env(
                "OASIS7_RECEIVER_SHUTDOWN_DRAIN",
                if drain { "1" } else { "0" },
            )
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        struct OwnedChild<'a>(&'a mut std::process::Child);
        impl Drop for OwnedChild<'_> {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let owned = OwnedChild(&mut child);
        let deadline = Instant::now() + Duration::from_secs(20);
        while !directory.join("network-dropped").exists() {
            if let Some(status) = owned.0.try_wait().unwrap() {
                // The early-exit control may create its marker and finish
                // between the first path check and this process-status read.
                assert!(
                    status.success() && directory.join("network-dropped").is_file(),
                    "child failed before controlled drop: {status}"
                );
                break;
            }
            assert!(
                Instant::now() < deadline,
                "child did not reach controlled drop"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        let receiver = directory.join("receiver");
        let temp = receiver.join("peer-record-receiver-v2.state.cbor.tmp");
        assert!(directory.join("persist-paused").is_file());
        assert!(
            temp.is_file(),
            "the real atomic write must be paused with durable temp bytes"
        );
        if drain {
            // A same-path lock probe demonstrates that the paused writer still
            // owns the lifetime after the public network value has been dropped.
            let lock = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(receiver.join("peer-record-receiver-v2.lock"))
                .unwrap();
            assert!(matches!(
                lock.try_lock(),
                Err(std::fs::TryLockError::WouldBlock)
            ));
            assert!(!directory.join("shutdown-complete").exists());
            std::fs::write(directory.join("persist-release"), b"continue").unwrap();
        }
        loop {
            if let Some(status) = owned.0.try_wait().unwrap() {
                assert!(status.success(), "controlled child failed: {status}");
                break;
            }
            assert!(Instant::now() < deadline, "controlled child did not exit");
            std::thread::sleep(Duration::from_millis(5));
        }
        let key = Keypair::ed25519_from_bytes([91; 32]).unwrap();
        let template =
            super::signed_discovery_peer_record(&key, Vec::new(), super::now_ms()).record;
        let mut cfg = config(&key, Some(template), Vec::new(), Some(receiver));
        cfg.peer_record_receiver.mode = PeerRecordReceiverMode::V2Only;
        let upgrade = Libp2pNetwork::upgrade_peer_record_receiver(&cfg);
        if drain {
            upgrade.expect("completed writer permits the original strict upgrade");
            assert!(!temp.exists());
        } else {
            assert!(
                format!("{:?}", upgrade.unwrap_err())
                    .contains("incomplete initialization material")
            );
            assert!(
                temp.is_file(),
                "strict rejection must preserve interrupted-write evidence"
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn receiver_persist_shutdown_child() {
    let Some(directory) = std::env::var_os("OASIS7_RECEIVER_SHUTDOWN_CHILD") else {
        return;
    };
    let directory = std::path::PathBuf::from(directory);
    let receiver = directory.join("receiver");
    let key = Keypair::ed25519_from_bytes([91; 32]).unwrap();
    let template = super::signed_discovery_peer_record(&key, Vec::new(), super::now_ms()).record;
    let cfg = config(&key, Some(template), Vec::new(), Some(receiver.clone()));
    Libp2pNetwork::initialize_peer_record_receiver(&cfg).unwrap();
    super::super::durable_peer_record_publisher::state_write_test_hook::install(
        receiver.join("peer-record-receiver-v2.state.cbor.tmp"),
        directory.clone(),
    );
    let network = Libp2pNetwork::try_new(cfg).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !directory.join("persist-paused").exists() {
        assert!(
            Instant::now() < deadline,
            "network did not persist its original local record"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(network);
    std::fs::write(directory.join("network-dropped"), b"dropped").unwrap();
    if std::env::var("OASIS7_RECEIVER_SHUTDOWN_DRAIN").as_deref() == Ok("1") {
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(receiver.join("peer-record-receiver-v2.lock"))
            .unwrap();
        while let Err(error) = lock.try_lock() {
            assert!(
                matches!(error, std::fs::TryLockError::WouldBlock),
                "writer lock failed: {error:?}"
            );
            assert!(
                Instant::now() < deadline,
                "writer did not release its original lock"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        std::fs::write(directory.join("shutdown-complete"), b"drained").unwrap();
    }
}

#[allow(dead_code)]
fn assert_peer_record_transport_err<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected peer record receiver transport rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}
