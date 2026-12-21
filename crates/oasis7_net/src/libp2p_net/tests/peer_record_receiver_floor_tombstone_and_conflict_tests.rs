#![allow(unused_imports)]
use super::*;

#[test]
fn dht_store_put_persists_tombstone_and_allows_a_higher_live_recovery() {
    use super::super::peer_record_admission::PeerRecordAdmissionBudget;
    use super::super::peer_record_store::PeerRecordStore;
    use libp2p::kad::Record;
    use libp2p::kad::store::{MemoryStoreConfig, RecordStore};

    let (_root, _local_keypair, local_template, receiver) = durable_relay_receiver_fixture();
    let remote_keypair = Keypair::generate_ed25519();
    let live = super::signed_discovery_peer_record(&remote_keypair, Vec::new(), now_ms());
    let live = super::super::peer_record::sign_peer_record_v2(
        &live.record,
        PeerRecordPublicationV2 {
            schema_version: 2,
            sequence: 1,
            state: PeerRecordPublicationStateV2::Live,
        },
        &remote_keypair,
    )
    .expect("sign live DHT record");
    assert_eq!(live.record.world_id, local_template.world_id);
    let tombstone = sign_tombstone(&remote_keypair, 2, "withdrawn-at-store");
    let recovered_live = super::super::peer_record::sign_peer_record_v2(
        &live.record,
        PeerRecordPublicationV2 {
            schema_version: 2,
            sequence: 3,
            state: PeerRecordPublicationStateV2::Live,
        },
        &remote_keypair,
    )
    .expect("sign higher live DHT record");
    let key = RecordKey::new(&oasis7_proto::distributed::dht_peer_record_key(
        &live.record.world_id,
        &live.record.peer_id,
    ));
    let mut store = PeerRecordStore::with_admission_budget_and_receiver(
        PeerId::random(),
        MemoryStoreConfig::default(),
        PeerRecordAdmissionBudget::shared(),
        receiver.clone(),
    );
    for signed in [&live, &tombstone] {
        store
            .put(Record {
                key: key.clone(),
                value: crate::util::to_canonical_cbor(signed).expect("encode signed record"),
                publisher: None,
                expires: None,
            })
            .expect("DHT store accepts the next signed floor record");
    }
    let superseded_err = receiver
        .lease_guard(&live)
        .err()
        .expect("tombstone floor supersedes sequence-1 live lease");
    assert!(
        format!("{superseded_err:?}")
            .contains("peer record does not match the current receiver floor"),
        "unexpected superseded lease error: {superseded_err:?}"
    );
    receiver
        .lease_guard(&tombstone)
        .expect("tombstone lease matches current floor")
        .validate()
        .expect("tombstone lease validates");
    let stored_tombstone = store.get(&key).expect("stored tombstone is forwardable");
    assert_eq!(
        serde_cbor::from_slice::<SignedPeerRecord>(&stored_tombstone.value)
            .expect("decode stored tombstone"),
        tombstone
    );

    store
        .put(Record {
            key: key.clone(),
            value: crate::util::to_canonical_cbor(&recovered_live)
                .expect("encode recovered live record"),
            publisher: None,
            expires: None,
        })
        .expect("higher live floor can replace a tombstone");
    let stored_live = store
        .get(&key)
        .expect("recovered live record is forwardable");
    assert_eq!(
        serde_cbor::from_slice::<SignedPeerRecord>(&stored_live.value)
            .expect("decode recovered live record"),
        recovered_live
    );
}

#[test]
fn v2_only_rejects_a_legacy_local_publisher_configuration_before_startup() {
    let keypair = Keypair::generate_ed25519();
    let template = super::signed_discovery_peer_record(&keypair, vec![], now_ms()).record;
    let result = Libp2pNetwork::try_new(Libp2pNetworkConfig {
        keypair: Some(keypair),
        peer_record: Some(template),
        peer_record_receiver: PeerRecordReceiverConfig {
            mode: PeerRecordReceiverMode::V2Only,
            directory: Some(std::path::PathBuf::from("unused-receiver-state")),
        },
        ..Default::default()
    });
    let error = match result {
        Err(error) => error,
        Ok(_) => panic!("strict V2 receive mode cannot publish a local V1 record"),
    };
    assert!(format!("{error:?}").contains("durable V2 publication"));
}

#[cfg(unix)]
#[test]
fn same_sequence_conflict_revokes_queued_dial_and_keeps_inflight_connection_unverified() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("build libp2p test runtime");
    let _runtime_guard = runtime.enter();

    let (_directory, local_keypair, local_template, receiver) = durable_relay_receiver_fixture();

    let remote_keypair = Keypair::generate_ed25519();
    let peer_id = PeerId::from(remote_keypair.public());
    let upstream = PeerId::random();
    let mut record = super::signed_discovery_peer_record(
        &remote_keypair,
        vec![crate::dht::PeerDiscoverySource::Dht],
        now_ms(),
    )
    .record;
    record.capability_lanes = vec![NetworkLane::Sync, NetworkLane::Control];
    record.direct_addrs = vec!["/ip4/127.0.0.1/tcp/4103".to_string()];
    let sign = |record: &oasis7_proto::distributed_dht::PeerRecord| {
        super::super::peer_record::sign_peer_record_v2(
            record,
            PeerRecordPublicationV2 {
                schema_version: 2,
                sequence: 2,
                state: PeerRecordPublicationStateV2::Live,
            },
            &remote_keypair,
        )
        .expect("sign V2 peer record")
    };
    let original = sign(&record);
    let mut forked_record = record.clone();
    forked_record.node_id.push_str("-fork");
    let conflict = sign(&forked_record);
    let mut swarm = build_swarm_with_receiver(
        &local_keypair,
        false,
        false,
        Duration::from_secs(3),
        super::super::wire_bytes::init_shared_wire_byte_counters(),
        receiver.clone(),
        None,
    );
    let mut cache = PeerRecordCache::with_dial_policy_and_receiver(
        DiscoveryClock::default(),
        swarm.behaviour().discovery_dial_policy(),
        receiver,
    );
    let mut observations = DiscoveryObservations::default();
    let mut known_paths = HashMap::new();
    let mut last_dialed_paths = HashMap::new();
    let mut active_paths = HashMap::new();
    let mut failed_path_labels = HashSet::new();
    let static_peers = HashSet::new();
    let policy = PeerManagerPolicy {
        min_active_discovery_sources: 0,
        min_peer_discovery_sources: 0,
        ..PeerManagerPolicy::default()
    };
    let ingress = DiscoveryIngress::PeerExchange { upstream };
    super::super::peer_record_candidate::process_signed_peer_record(
        &mut swarm,
        &mut cache,
        &mut observations,
        &mut known_paths,
        &mut last_dialed_paths,
        &active_paths,
        &mut failed_path_labels,
        Some(&local_template),
        &policy,
        &static_peers,
        original.clone(),
        ingress.clone(),
    )
    .expect("install original V2 candidate");
    let active_path = known_paths
        .get(&peer_id)
        .and_then(|paths| paths.first())
        .expect("original record path")
        .clone();
    assert!(
        active_path
            .record_lease
            .as_ref()
            .expect("discovered path carries its record lease")
            .validate()
            .is_ok()
    );
    let queued_old_path = active_path.clone();
    active_paths.insert(peer_id, active_path);
    assert_eq!(
        super::super::runtime_loop::filter_request_peers_by_lane(
            vec![peer_id],
            "/aw/node/replication/fetch-blob/1.0.0",
            &cache,
        ),
        Vec::<PeerId>::new(),
        "the active session is restricted by its signed capability metadata"
    );

    let event_healths = Arc::new(Mutex::new(HashMap::new()));
    let event_block_artifacts = Arc::new(Mutex::new(HashMap::new()));
    let event_errors = Arc::new(Mutex::new(Vec::new()));
    let event_reachability = Arc::new(Mutex::new(Default::default()));
    let mut pending_quarantine_disconnects = HashSet::new();
    let (mut healths, mut quarantined, mut admitted) =
        super::super::connection_lifecycle::refresh_peer_manager_views(
            &mut swarm,
            &cache,
            &observations,
            &active_paths,
            &HashSet::new(),
            &policy,
            &event_healths,
            &event_block_artifacts,
            &mut pending_quarantine_disconnects,
            &event_errors,
            16,
            &event_reachability,
        );
    assert!(healths.contains_key(&peer_id));
    assert!(quarantined.is_empty());
    assert!(
        event_healths
            .lock()
            .expect("health snapshot")
            .get(&peer_id.to_string())
            .expect("original health entry")
            .discovery_sources
            .contains(&crate::dht::PeerDiscoverySource::PeerExchange)
    );

    // Keep one queued path for the final gate, and separately start a dial
    // before conflict isolation to model an in-flight transport attempt.
    let mut queued_swarm = build_swarm_with_receiver(
        &local_keypair,
        false,
        false,
        Duration::from_secs(3),
        super::super::wire_bytes::init_shared_wire_byte_counters(),
        cache.receiver(),
        None,
    );
    let mut queued_dials = HashMap::new();
    let mut started_dials = HashMap::new();
    super::super::transport_paths::dial_transport_path(
        &mut swarm,
        &mut started_dials,
        queued_old_path.clone(),
    )
    .expect("the live record lease initially authorizes a started dial");
    assert!(started_dials.contains_key(&peer_id));

    let error = super::super::peer_record_candidate::process_signed_peer_record(
        &mut swarm,
        &mut cache,
        &mut observations,
        &mut known_paths,
        &mut last_dialed_paths,
        &active_paths,
        &mut failed_path_labels,
        Some(&local_template),
        &policy,
        &static_peers,
        conflict,
        ingress,
    )
    .expect_err("same-sequence signed fork must isolate the peer");
    assert!(error.invalidates_peer_projection());
    assert!(cache.get(&peer_id).is_none());
    assert!(
        cache.get_for_forwarding(&peer_id).is_none(),
        "an isolated floor cannot forward either a live candidate or tombstone evidence"
    );
    assert!(
        cache.session_record(&peer_id).is_some(),
        "conflict must retain metadata while the session is active"
    );
    assert!(cache.prune(&active_paths));
    assert!(cache.session_record(&peer_id).is_some());
    assert!(!known_paths.contains_key(&peer_id));
    assert!(!last_dialed_paths.contains_key(&peer_id));
    let queued_error = super::super::transport_paths::dial_transport_path(
        &mut queued_swarm,
        &mut queued_dials,
        queued_old_path.clone(),
    )
    .expect_err("the final gate must reject a queued dial after durable conflict isolation");
    assert!(format!("{queued_error:?}").contains("stale or isolated"));
    assert!(
        queued_dials.is_empty(),
        "a rejected queue item starts no dial"
    );
    assert_eq!(
        super::super::runtime_loop::filter_request_peers_by_lane(
            vec![peer_id],
            "/aw/node/replication/fetch-blob/1.0.0",
            &cache,
        ),
        Vec::<PeerId>::new(),
        "an invalidated record must not make a restricted active session appear unknown"
    );

    (healths, quarantined, admitted) =
        super::super::connection_lifecycle::refresh_peer_manager_views_after_record_error(
            &error,
            &mut swarm,
            &cache,
            &observations,
            &active_paths,
            &admitted,
            &policy,
            &event_healths,
            &event_block_artifacts,
            &mut pending_quarantine_disconnects,
            &event_errors,
            16,
            &event_reachability,
        )
        .expect("same-sequence conflicts refresh the production health projection");
    assert_eq!(
        event_healths
            .lock()
            .expect("refreshed health snapshot")
            .get(&peer_id.to_string())
            .expect("active session health remains published")
            .discovery_sources,
        Vec::<crate::dht::PeerDiscoverySource>::new(),
        "the invalidated record must not preserve its old source attribution"
    );
    let active_health = healths
        .get(&peer_id)
        .expect("active session remains visible to health projection");
    assert!(active_health.discovery_sources.is_empty());
    assert!(
        active_health
            .issues
            .contains(&PeerManagerHealthIssue::MissingPeerRecord)
    );
    assert!(quarantined.is_empty());
    assert!(admitted.contains(&peer_id));
    assert!(observations.observed_sources(&original).is_empty());

    let connection_id = libp2p::swarm::ConnectionId::new_unchecked(9_001);
    let endpoint = libp2p::core::connection::ConnectedPoint::Dialer {
        address: queued_old_path.addr.clone(),
        role_override: libp2p::core::connection::Endpoint::Dialer,
        port_use: libp2p::core::transport::PortUse::New,
    };
    let mut established_paths = HashMap::new();
    let mut established_by_peer = HashMap::new();
    // The already-started attempt can still produce ConnectionEstablished,
    // but the production lifecycle helper cannot restore the invalidated lease.
    let (established_path, dialed_addr) =
        super::super::connection_lifecycle::record_established_connection(
            &known_paths,
            &mut active_paths,
            &mut last_dialed_paths,
            &mut failed_path_labels,
            &mut established_paths,
            &mut established_by_peer,
            peer_id,
            connection_id,
            &endpoint,
        );
    let established_path = established_path.expect("established connection path");
    assert_eq!(dialed_addr, Some(queued_old_path.addr.clone()));
    assert!(
        established_path.record_lease.is_none(),
        "a connection event arriving after invalidation is only an unverified path"
    );
    assert!(
        active_paths[&peer_id].record_lease.is_none(),
        "ConnectionEstablished must not restore the stale candidate lease"
    );
    assert!(cache.get(&peer_id).is_none(), "no candidate is reinstalled");
    assert!(observations.observed_sources(&original).is_empty());
    assert_eq!(
        super::super::runtime_loop::filter_request_peers_by_lane(
            vec![peer_id],
            "/aw/node/replication/fetch-blob/1.0.0",
            &cache,
        ),
        Vec::<PeerId>::new(),
        "an unverified established path does not erase the session's old restrictions"
    );

    (healths, quarantined, admitted) =
        super::super::connection_lifecycle::refresh_peer_manager_views(
            &mut swarm,
            &cache,
            &observations,
            &active_paths,
            &admitted,
            &policy,
            &event_healths,
            &event_block_artifacts,
            &mut pending_quarantine_disconnects,
            &event_errors,
            16,
            &event_reachability,
        );
    let established_health = healths
        .get(&peer_id)
        .expect("the established transport remains visible");
    assert!(established_health.discovery_sources.is_empty());
    assert!(
        established_health
            .issues
            .contains(&PeerManagerHealthIssue::MissingPeerRecord)
    );
    assert!(quarantined.is_empty());
    assert!(admitted.contains(&peer_id));
    assert!(
        event_healths
            .lock()
            .expect("post-establishment health snapshot")
            .get(&peer_id.to_string())
            .expect("established session health remains projected")
            .discovery_sources
            .is_empty()
    );

    let ordinary_error = super::super::peer_record_candidate::PeerRecordInstallError::Rejected(
        crate::error::WorldError::NetworkProtocolUnavailable {
            protocol: "ordinary invalid record".into(),
        },
    );
    assert!(
        super::super::connection_lifecycle::refresh_peer_manager_views_after_record_error(
            &ordinary_error,
            &mut swarm,
            &cache,
            &observations,
            &active_paths,
            &admitted,
            &policy,
            &event_healths,
            &event_block_artifacts,
            &mut pending_quarantine_disconnects,
            &event_errors,
            16,
            &event_reachability,
        )
        .is_none()
    );
}

#[cfg(unix)]
#[test]
fn v2_only_receiver_starts_with_durable_publisher_and_rejects_v1_records() {
    use oasis7_proto::distributed_dht::{PeerRecordPublicationStateV2, PeerRecordPublicationV2};

    let temp_root = tempfile::tempdir_in(
        std::env::temp_dir()
            .canonicalize()
            .expect("canonical temp root"),
    )
    .expect("strict receiver fixture root");
    let local_keypair = Keypair::generate_ed25519();
    let mut local_template =
        super::signed_discovery_peer_record(&local_keypair, Vec::new(), now_ms()).record;
    local_template.direct_addrs.clear();

    let config = Libp2pNetworkConfig {
        keypair: Some(local_keypair.clone()),
        peer_record: Some(local_template),
        peer_record_publication_directory: Some(temp_root.path().join("publisher")),
        peer_record_receiver: PeerRecordReceiverConfig {
            mode: PeerRecordReceiverMode::V2Only,
            directory: Some(temp_root.path().join("receiver")),
        },
        listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".parse().expect("TCP listener")],
        republish_interval_ms: 0,
        discovery_query_interval_ms: 0,
        bootstrap_redial_interval_ms: 0,
        allow_loopback_external_addrs_for_testing: true,
        request_response_timeout: Duration::from_secs(3),
        ..Libp2pNetworkConfig::default()
    };
    Libp2pNetwork::initialize_peer_record_publication(&config)
        .expect("initialize durable local V2 publisher");
    Libp2pNetwork::initialize_peer_record_receiver(&config)
        .expect("initialize V2-only inbound floor");
    let network = Libp2pNetwork::try_new(config)
        .expect("V2-only receiver starts with its durable local publisher");

    let remote_keypair = Keypair::generate_ed25519();
    let mut remote_record =
        super::signed_discovery_peer_record(&remote_keypair, Vec::new(), now_ms()).record;
    remote_record.direct_addrs.clear();
    let v2 = super::super::peer_record::sign_peer_record_v2(
        &remote_record,
        PeerRecordPublicationV2 {
            schema_version: 2,
            sequence: 1,
            state: PeerRecordPublicationStateV2::Live,
        },
        &remote_keypair,
    )
    .expect("sign V2 remote record");
    let put_result = network.put_peer_record("world-a", &v2);
    let stored_v2 = network
        .get_peer_record("world-a", &v2.record.peer_id)
        .expect("read locally stored V2 record")
        .expect("V2 record passed the strict receiver and reached the DHT store");
    assert_eq!(stored_v2, v2);
    if let Err(error) = put_result {
        assert!(
            format!("{error:?}")
                .contains("kad put_record failed: the quorum failed; needed 1 peers"),
            "V2 passed local strict admission; only an unavailable remote quorum may fail: {error:?}"
        );
    }

    let v1 = super::super::peer_record::sign_peer_record(&remote_record, &remote_keypair)
        .expect("sign legacy remote record");
    let error = network
        .put_peer_record("world-a", &v1)
        .expect_err("V2-only receiver rejects a V1 record at the DHT store");
    assert!(
        format!("{error:?}").contains("the value is too large to be stored"),
        "unexpected V1 rejection: {error:?}"
    );
    assert_eq!(
        network
            .get_peer_record("world-a", &v2.record.peer_id)
            .expect("read after V1 rejection")
            .expect("the accepted V2 record remains stored"),
        v2,
        "rejected V1 input cannot replace the accepted V2 record"
    );
}
