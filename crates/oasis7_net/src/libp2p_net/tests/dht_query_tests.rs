use super::*;

fn dispatch_encoded_record<T: serde::Serialize>(
    key_label: &str,
    value: &T,
    pending: &mut PendingDhtQuery,
) {
    let key = key_label.to_string();
    let record = kad::Record {
        key: RecordKey::new(&key),
        value: to_canonical_cbor(value).expect("encode dht record"),
        publisher: None,
        expires: None,
    };
    let result = kad::QueryResult::GetRecord(Ok(kad::GetRecordOk::FoundRecord(kad::PeerRecord {
        peer: None,
        record,
    })));
    handle_dht_progress(
        pending,
        result,
        true,
        &crate::libp2p_net::peer_record_time::DiscoveryClock::default(),
    );
}

#[test]
fn dht_get_providers_collects_results() {
    let (sender, receiver) = std::sync::mpsc::channel();
    let mut pending = PendingDhtQuery::GetProviders {
        response: Some(sender),
        providers: HashSet::new(),
        error: None,
    };
    let key_label = "providers".to_string();
    let key = RecordKey::new(&key_label);
    let mut providers = HashSet::new();
    providers.insert(PeerId::random());
    providers.insert(PeerId::random());
    let expected: HashSet<String> = providers.iter().map(|peer| peer.to_string()).collect();
    let result =
        kad::QueryResult::GetProviders(Ok(kad::GetProvidersOk::FoundProviders { key, providers }));
    handle_dht_progress(
        &mut pending,
        result,
        true,
        &crate::libp2p_net::peer_record_time::DiscoveryClock::default(),
    );
    let records = receiver
        .recv()
        .expect("command response")
        .expect("get providers");
    let actual: HashSet<String> = records
        .into_iter()
        .map(|record| record.provider_id)
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn build_swarm_supports_more_than_default_max_provider_records() {
    let keypair = Keypair::generate_ed25519();
    let mut swarm = crate::libp2p_net::swarm_behaviour::build_swarm(
        &keypair,
        false,
        true,
        Duration::from_secs(30),
        crate::libp2p_net::wire_bytes::init_shared_wire_byte_counters(),
    );

    for idx in 0..1100 {
        let key = RecordKey::new(&format!("provider-key-{idx}"));
        swarm
            .behaviour_mut()
            .kademlia
            .start_providing(key)
            .unwrap_or_else(|err| panic!("start_providing should exceed default 1024 cap: {err}"));
    }
}

#[test]
fn dht_get_world_head_decodes_record() {
    let head = WorldHeadAnnounce {
        world_id: "w1".to_string(),
        height: 9,
        block_hash: "b1".to_string(),
        state_root: "s1".to_string(),
        timestamp_ms: 42,
        signature: "sig".to_string(),
    };
    let (sender, receiver) = std::sync::mpsc::channel();
    let mut pending = PendingDhtQuery::GetWorldHead {
        response: Some(sender),
        head: None,
        error: None,
    };
    dispatch_encoded_record("head", &head, &mut pending);
    let loaded = receiver
        .recv()
        .expect("command response")
        .expect("get head");
    assert_eq!(loaded, Some(head));
}

#[test]
fn dht_get_membership_directory_decodes_record() {
    let snapshot = MembershipDirectorySnapshot {
        world_id: "w1".to_string(),
        requester_id: "seq-1".to_string(),
        requested_at_ms: 99,
        reason: Some("sync".to_string()),
        validators: vec!["seq-1".to_string(), "seq-2".to_string()],
        quorum_threshold: 2,
        signature_key_id: None,
        signature: None,
    };
    let (sender, receiver) = std::sync::mpsc::channel();
    let mut pending = PendingDhtQuery::GetMembershipDirectory {
        response: Some(sender),
        snapshot: None,
        error: None,
    };
    dispatch_encoded_record("membership", &snapshot, &mut pending);
    let loaded = receiver
        .recv()
        .expect("command response")
        .expect("get membership");
    assert_eq!(loaded, Some(snapshot));
}

#[test]
fn dht_get_peer_record_decodes_and_verifies_record() {
    let keypair = Keypair::generate_ed25519();
    let peer_id = PeerId::from(keypair.public());
    let signed = signed_test_peer_record(
        &keypair,
        peer_id,
        &["/ip4/127.0.0.1/tcp/4102"],
        &[],
        &["/dns4/relay.example/tcp/443"],
        now_ms(),
    );
    let (sender, receiver) = std::sync::mpsc::channel();
    let mut pending = PendingDhtQuery::GetPeerRecord {
        peer_id,
        response: Some(sender),
        record: None,
        error: None,
    };
    dispatch_encoded_record("peer-record", &signed, &mut pending);
    let loaded = receiver
        .recv()
        .expect("command response")
        .expect("get peer record");
    assert_eq!(loaded, Some(signed));
}

#[test]
fn typed_dht_timeout_and_malformed_record_have_distinct_origins() {
    use oasis7_proto::network_failure::{FailureCause, FailureEvidence, FailureOrigin};
    for malformed_first in [false, true] {
        let (sender, receiver) = std::sync::mpsc::channel();
        let mut pending = PendingDhtQuery::GetWorldHead {
            response: Some(sender),
            head: None,
            error: None,
        };
        let key = RecordKey::new(&"typed-dht-head");
        let clock = crate::libp2p_net::peer_record_time::DiscoveryClock::default();
        if malformed_first {
            handle_dht_progress(
                &mut pending,
                kad::QueryResult::GetRecord(Ok(kad::GetRecordOk::FoundRecord(kad::PeerRecord {
                    peer: Some(PeerId::random()),
                    record: kad::Record {
                        key: key.clone(),
                        value: b"malformed".to_vec(),
                        publisher: None,
                        expires: None,
                    },
                }))),
                false,
                &clock,
            );
        }
        handle_dht_progress(
            &mut pending,
            kad::QueryResult::GetRecord(Err(kad::GetRecordError::Timeout { key })),
            true,
            &clock,
        );
        let err = receiver.recv().unwrap().expect_err("query must fail");
        let facts = err.network_failure(None);
        assert_eq!(
            facts.origin,
            if malformed_first {
                FailureOrigin::DecodeValidation
            } else {
                FailureOrigin::Dht
            }
        );
        assert_eq!(
            facts.cause,
            if malformed_first {
                FailureCause::Validation
            } else {
                FailureCause::Timeout
            }
        );
        assert_eq!(facts.evidence, FailureEvidence::LocalObservation);
        assert!(!facts.is_connection_gap());
    }
}

#[test]
fn typed_dht_discovery_timeout_is_not_legacy_interpretation() {
    let mut pending = PendingDhtQuery::DiscoverPeers {
        peers: HashSet::new(),
        error: None,
    };
    let action = handle_dht_progress(
        &mut pending,
        kad::QueryResult::GetProviders(Err(kad::GetProvidersError::Timeout {
            key: RecordKey::new(&"discovery"),
            closest_peers: vec![],
        })),
        true,
        &crate::libp2p_net::peer_record_time::DiscoveryClock::default(),
    );
    let crate::libp2p_net::kad_queries::DhtProgressAction::DiscoveryError(err) = action else {
        panic!("expected discovery failure");
    };
    let facts = err.network_failure(None);
    assert_eq!(
        facts.origin,
        oasis7_proto::network_failure::FailureOrigin::Dht
    );
    assert_eq!(
        facts.cause,
        oasis7_proto::network_failure::FailureCause::Timeout
    );
    assert_eq!(
        facts.evidence,
        oasis7_proto::network_failure::FailureEvidence::LocalObservation
    );
}
