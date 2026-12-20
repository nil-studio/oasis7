use super::*;

#[test]
fn rr_fallback_keeps_dht_miss_trigger_through_remote_record_install() {
    let local_key = Keypair::generate_ed25519();
    let target_key = Keypair::generate_ed25519();
    let target = PeerId::from(target_key.public());
    let rendezvous_server = PeerId::random();
    let proxy = PeerId::random();
    let context = super::super::super::rendezvous_trigger::RendezvousTriggerContext::new(
        target,
        rendezvous_server,
        Instant::now(),
    );
    let mut pending = super::super::super::kad_queries::PendingDhtQuery::DiscoverPeerRecord {
        peer_id: target,
        upstream: None,
        record: None,
        error: None,
        rendezvous_triggers: Some(context.clone()),
    };
    let key = "rendezvous-fallback".to_string();
    let DhtProgressAction::DiscoverPeerRecord {
        peer_id: completed_peer,
        upstream,
        result,
        rendezvous_triggers,
    } = super::super::super::kad_queries::handle_dht_progress(
        &mut pending,
        kad::QueryResult::GetRecord(Err(kad::GetRecordError::NotFound {
            key: RecordKey::new(&key),
            closest_peers: Vec::new(),
        })),
        true,
        &super::super::super::peer_record_time::DiscoveryClock::default(),
    )
    else {
        panic!("DHT not-found should return the pending peer-record lookup");
    };
    assert_eq!(completed_peer, target);
    assert_eq!(upstream, None);
    assert!(matches!(*result, Ok(None)));
    let context = super::super::super::rendezvous_trigger::context_for_dht_result(
        rendezvous_triggers,
        upstream,
        true,
    )
    .expect("a DHT miss remains eligible for its RR fallback");

    let mut swarm = super::super::super::swarm_behaviour::build_swarm(
        &local_key,
        false,
        true,
        Duration::from_secs(30),
        super::super::super::wire_bytes::init_shared_wire_byte_counters(),
    );
    let mut pending_dht = HashMap::new();
    let mut pending_rr = HashMap::new();
    let mut pending_cached = HashSet::new();
    let mut cooldowns = HashMap::new();
    let traffic_metrics = super::super::super::traffic_metrics::init_shared_traffic_metrics();
    super::super::super::rendezvous_trigger::queue_cached_record_fallback(
        &mut swarm,
        &mut pending_dht,
        &mut pending_rr,
        &mut pending_cached,
        &mut cooldowns,
        &traffic_metrics,
        &[proxy],
        target,
        PeerId::from(local_key.public()),
        Some(&context),
    );
    let request = pending_rr
        .into_values()
        .find(|request| matches!(request, super::super::super::discovery::PendingPeerRecordRequest::CachedPeerRecord { peer_id, .. } if *peer_id == target))
        .expect("the DHT miss queues the cached-record RR fallback");
    let signed = signed_discovery_peer_record(
        &target_key,
        vec![crate::dht::PeerDiscoverySource::PeerExchange],
        crate::libp2p_net::now_ms(),
    );
    let (cache, observations, diagnostics) =
        handle_cached_peer_exchange_response(&local_key, &signed, request, proxy, &[]);
    assert_eq!(cache.get(&target), Some(&signed));
    assert_eq!(
        observations.observed_sources(&signed),
        vec![crate::dht::PeerDiscoverySource::PeerExchange]
    );
    assert_eq!(
        observations.rendezvous_trigger_servers(&signed, Instant::now()),
        vec![rendezvous_server]
    );
    assert!(diagnostics.iter().any(|message| {
        message.starts_with("rendezvous-trigger-observation")
            && message.contains(&rendezvous_server.to_string())
            && message.contains(&proxy.to_string())
    }));
}

#[test]
fn wrong_target_and_expired_rr_contexts_do_not_attribute_triggers() {
    let local_key = Keypair::generate_ed25519();
    let requested_key = Keypair::generate_ed25519();
    let requested_peer = PeerId::from(requested_key.public());
    let returned_key = Keypair::generate_ed25519();
    let proxy = PeerId::random();
    let server = PeerId::random();
    let wrong_target_context =
        super::super::super::rendezvous_trigger::RendezvousTriggerContext::new(
            requested_peer,
            server,
            Instant::now(),
        );
    let wrong_target_record = signed_discovery_peer_record(
        &returned_key,
        vec![crate::dht::PeerDiscoverySource::PeerExchange],
        crate::libp2p_net::now_ms(),
    );
    let (wrong_cache, wrong_observations, _) = handle_cached_peer_exchange_response(
        &local_key,
        &wrong_target_record,
        cached_peer_record_request(requested_peer, proxy, Some(wrong_target_context.clone())),
        proxy,
        &[],
    );
    assert!(wrong_cache.get(&requested_peer).is_none());
    assert!(
        wrong_target_context
            .active_evidence(Instant::now())
            .is_empty()
    );
    assert!(
        wrong_observations
            .rendezvous_trigger_servers(&wrong_target_record, Instant::now())
            .is_empty()
    );

    let expired_context = super::super::super::rendezvous_trigger::RendezvousTriggerContext::new(
        requested_peer,
        server,
        Instant::now() - Duration::from_secs(60),
    );
    let valid_record = signed_discovery_peer_record(
        &requested_key,
        vec![crate::dht::PeerDiscoverySource::PeerExchange],
        crate::libp2p_net::now_ms(),
    );
    let (valid_cache, valid_observations, diagnostics) = handle_cached_peer_exchange_response(
        &local_key,
        &valid_record,
        cached_peer_record_request(requested_peer, proxy, Some(expired_context.clone())),
        proxy,
        &[],
    );
    assert_eq!(valid_cache.get(&requested_peer), Some(&valid_record));
    assert!(expired_context.active_evidence(Instant::now()).is_empty());
    assert!(
        valid_observations
            .rendezvous_trigger_servers(&valid_record, Instant::now())
            .is_empty()
    );
    assert!(
        diagnostics
            .iter()
            .all(|message| !message.starts_with("rendezvous-trigger-observation"))
    );
}

#[test]
fn rr_success_links_only_the_current_attempt_evidence() {
    let local_key = Keypair::generate_ed25519();
    let target_key = Keypair::generate_ed25519();
    let target = PeerId::from(target_key.public());
    let proxy = PeerId::random();
    let server = PeerId::random();
    let context = super::super::super::rendezvous_trigger::RendezvousTriggerContext::new(
        target,
        server,
        Instant::now(),
    );
    let signed = signed_discovery_peer_record(
        &target_key,
        vec![crate::dht::PeerDiscoverySource::PeerExchange],
        crate::libp2p_net::now_ms(),
    );
    let (cache, observations, diagnostics) = handle_cached_peer_exchange_response(
        &local_key,
        &signed,
        cached_peer_record_request(target, proxy, Some(context.clone())),
        proxy,
        &[],
    );
    assert_eq!(cache.get(&target), Some(&signed));
    assert_eq!(
        observations.rendezvous_trigger_servers(&signed, Instant::now()),
        vec![server]
    );
    assert!(context.active_evidence(Instant::now()).is_empty());
    assert!(diagnostics.iter().any(|message| {
        message.starts_with("rendezvous-trigger-observation")
            && message.contains(&target.to_string())
            && message.contains(&proxy.to_string())
            && message.contains(&server.to_string())
    }));
}

#[cfg(unix)]
#[test]
fn exact_duplicate_remote_record_merges_trigger_without_refreshing_candidate() {
    use oasis7_proto::distributed_dht::{PeerRecordPublicationStateV2, PeerRecordPublicationV2};

    let local_key = Keypair::generate_ed25519();
    let local_template = signed_discovery_peer_record(&local_key, Vec::new(), 1).record;
    let (_root, receiver) = initialized_receiver(&local_key, &local_template);
    let target_key = Keypair::generate_ed25519();
    let target = PeerId::from(target_key.public());
    let upstream = PeerId::random();
    let mut body =
        signed_discovery_peer_record(&target_key, Vec::new(), crate::libp2p_net::now_ms()).record;
    body.direct_addrs.clear();
    let signed = super::super::super::peer_record::sign_peer_record_v2(
        &body,
        PeerRecordPublicationV2 {
            schema_version: 2,
            sequence: 1,
            state: PeerRecordPublicationStateV2::Live,
        },
        &target_key,
    )
    .expect("sign V2 record");
    let mut harness = TriggerCandidateHarness::with_receiver(&local_key, local_template, receiver);
    let admit = || {
        let payload = to_canonical_cbor(&signed).expect("encode exact signed record");
        super::super::super::peer_record_admission::AdmittedPeerRecord::admit_and_decode_with(
            &super::super::super::peer_record_admission::PeerRecordAdmissionBudget::shared(),
            Some(upstream),
            super::super::super::peer_record_admission::PeerRecordAdmissionWorkUnit::PeerRecordResponse,
            &payload,
            super::super::super::peer_record::MAX_SIGNED_PEER_RECORD_BYTES,
            super::super::super::peer_record::decode_peer_record,
        )
        .expect("admit exact signed record")
    };

    harness
        .install_admitted(
            admit(),
            Some(upstream),
            super::super::super::peer_record_admission::PeerRecordAdmissionWorkUnit::PeerRecordResponse,
            super::super::super::peer_discovery_observations::DiscoveryIngress::PeerExchange { upstream },
            None,
        )
        .expect("first live record installs");
    let original_candidate = harness
        .cache
        .get(&target)
        .cloned()
        .expect("candidate installed");
    let original_sources = harness.observations.observed_sources(&signed);
    let server = PeerId::random();
    let context = super::super::super::rendezvous_trigger::RendezvousTriggerContext::new(
        target,
        server,
        Instant::now(),
    );
    harness
        .install_admitted(
            admit(),
            Some(upstream),
            super::super::super::peer_record_admission::PeerRecordAdmissionWorkUnit::PeerRecordResponse,
            super::super::super::peer_discovery_observations::DiscoveryIngress::PeerExchange { upstream },
            Some(&context),
        )
        .expect("exact remote duplicate is idempotent");

    assert_eq!(harness.cache.get(&target), Some(&original_candidate));
    assert_eq!(
        harness.observations.observed_sources(&signed),
        original_sources
    );
    assert_eq!(
        harness
            .observations
            .rendezvous_trigger_servers(&signed, Instant::now()),
        vec![server],
        "the exact successful remote response may merge its current trigger"
    );
    assert!(context.active_evidence(Instant::now()).is_empty());
}

#[test]
fn local_kad_record_drops_rendezvous_trigger_without_backfilling_observation() {
    let local_key = Keypair::generate_ed25519();
    let target_key = Keypair::generate_ed25519();
    let target = PeerId::from(target_key.public());
    let rendezvous_server = PeerId::random();
    let signed = signed_discovery_peer_record(
        &target_key,
        vec![crate::dht::PeerDiscoverySource::Dht],
        crate::libp2p_net::now_ms(),
    );
    let context = super::super::super::rendezvous_trigger::RendezvousTriggerContext::new(
        target,
        rendezvous_server,
        Instant::now(),
    );
    let mut pending = super::super::super::kad_queries::PendingDhtQuery::DiscoverPeerRecord {
        peer_id: target,
        upstream: None,
        record: None,
        error: None,
        rendezvous_triggers: Some(context.clone()),
    };
    let key = "local-cache-peer-record".to_string();
    let found = kad::QueryResult::GetRecord(Ok(kad::GetRecordOk::FoundRecord(kad::PeerRecord {
        peer: None,
        record: kad::Record {
            key: RecordKey::new(&key),
            value: to_canonical_cbor(&signed).expect("encode local cached record"),
            publisher: None,
            expires: None,
        },
    })));
    let DhtProgressAction::DiscoverPeerRecord {
        upstream: None,
        result,
        rendezvous_triggers,
        ..
    } = super::super::super::kad_queries::handle_dht_progress(
        &mut pending,
        found,
        true,
        &super::super::super::peer_record_time::DiscoveryClock::default(),
    )
    else {
        panic!("local Kademlia result should complete the query");
    };
    let triggers = super::super::super::rendezvous_trigger::context_for_dht_result(
        rendezvous_triggers,
        None,
        false,
    );
    assert!(triggers.is_none());
    assert!(context.active_evidence(Instant::now()).is_empty());
    let admitted = result
        .expect("valid local signed record")
        .expect("record found");

    let template = signed_discovery_peer_record(&local_key, Vec::new(), 1).record;
    let mut harness = TriggerCandidateHarness::new(&local_key, template);
    harness
        .install_admitted(
            admitted,
            None,
            super::super::super::peer_record_admission::PeerRecordAdmissionWorkUnit::KadDiscoveryPeerRecordResult,
            super::super::super::peer_discovery_observations::DiscoveryIngress::Dht { upstream: None },
            None,
        )
        .expect("local cache record retains normal candidate handling");
    assert!(
        harness
            .observations
            .rendezvous_trigger_servers(&signed, Instant::now())
            .is_empty()
    );
}

#[cfg(unix)]
#[test]
fn successful_tombstone_consumes_trigger_before_a_later_live_record() {
    use oasis7_proto::distributed_dht::{PeerRecordPublicationStateV2, PeerRecordPublicationV2};

    let local_key = Keypair::generate_ed25519();
    let local_template = signed_discovery_peer_record(&local_key, Vec::new(), 1).record;
    let (_root, receiver) = initialized_receiver(&local_key, &local_template);

    let target_key = Keypair::generate_ed25519();
    let target = PeerId::from(target_key.public());
    let upstream = PeerId::random();
    let mut body =
        signed_discovery_peer_record(&target_key, Vec::new(), crate::libp2p_net::now_ms()).record;
    body.direct_addrs.clear();
    body.hole_punch_addrs.clear();
    body.relay_addrs.clear();
    let tombstone = super::super::super::peer_record::sign_peer_record_v2(
        &body,
        PeerRecordPublicationV2 {
            schema_version: 2,
            sequence: 1,
            state: PeerRecordPublicationStateV2::Tombstone,
        },
        &target_key,
    )
    .expect("sign tombstone");
    let live = super::super::super::peer_record::sign_peer_record_v2(
        &body,
        PeerRecordPublicationV2 {
            schema_version: 2,
            sequence: 2,
            state: PeerRecordPublicationStateV2::Live,
        },
        &target_key,
    )
    .expect("sign resumed live record");

    let trigger = super::super::super::rendezvous_trigger::RendezvousTriggerContext::new(
        target,
        PeerId::random(),
        Instant::now(),
    );
    let mut harness = TriggerCandidateHarness::with_receiver(&local_key, local_template, receiver);

    for (signed, sequence) in [(&tombstone, 1), (&live, 2)] {
        assert_eq!(signed.publication.as_ref().unwrap().sequence, sequence);
        let payload = to_canonical_cbor(signed).expect("encode signed V2 record");
        let admitted = super::super::super::peer_record_admission::AdmittedPeerRecord::admit_and_decode_with(
            &super::super::super::peer_record_admission::PeerRecordAdmissionBudget::shared(),
            Some(upstream),
            super::super::super::peer_record_admission::PeerRecordAdmissionWorkUnit::PeerRecordResponse,
            &payload,
            super::super::super::peer_record::MAX_SIGNED_PEER_RECORD_BYTES,
            super::super::super::peer_record::decode_peer_record,
        )
        .expect("admit signed record");
        harness
            .install_admitted(
                admitted,
                Some(upstream),
                super::super::super::peer_record_admission::PeerRecordAdmissionWorkUnit::PeerRecordResponse,
                super::super::super::peer_discovery_observations::DiscoveryIngress::PeerExchange {
                    upstream,
                },
                Some(&trigger),
            )
            .expect("tombstone and higher live record are both accepted");
    }
    assert!(trigger.active_evidence(Instant::now()).is_empty());
    assert_eq!(harness.cache.get(&target), Some(&live));
    assert!(
        harness
            .observations
            .rendezvous_trigger_servers(&live, Instant::now())
            .is_empty()
    );
}
