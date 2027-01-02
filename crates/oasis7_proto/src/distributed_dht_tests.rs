use super::{
    PeerDeploymentMode, PeerDiscoverySource, PeerNodeRole, PeerReachabilityClass, PeerRecord,
    PeerRecordPublicationStateV2, PeerRecordPublicationV2, ProviderRecord, SignedPeerRecord,
};
use crate::distributed_net::NetworkLane;

#[test]
fn provider_record_deserializes_legacy_json_without_capability_fields() {
    let legacy_json = r#"{"provider_id":"peer-1","last_seen_ms":42}"#;
    let record: ProviderRecord = serde_json::from_str(legacy_json).expect("deserialize");
    assert_eq!(record.provider_id, "peer-1");
    assert_eq!(record.last_seen_ms, 42);
    assert_eq!(record.storage_total_bytes, None);
    assert_eq!(record.storage_available_bytes, None);
    assert_eq!(record.uptime_ratio_per_mille, None);
    assert_eq!(record.challenge_pass_ratio_per_mille, None);
    assert_eq!(record.load_ratio_per_mille, None);
    assert_eq!(record.p50_read_latency_ms, None);
}

#[test]
fn provider_record_omits_empty_capability_fields_in_json() {
    let record = ProviderRecord {
        provider_id: "peer-1".to_string(),
        last_seen_ms: 42,
        storage_total_bytes: None,
        storage_available_bytes: None,
        uptime_ratio_per_mille: None,
        challenge_pass_ratio_per_mille: None,
        load_ratio_per_mille: None,
        p50_read_latency_ms: None,
    };
    let encoded = serde_json::to_value(&record).expect("serialize");
    let object = encoded.as_object().expect("json object");
    assert_eq!(
        object.get("provider_id").and_then(|v| v.as_str()),
        Some("peer-1")
    );
    assert_eq!(
        object.get("last_seen_ms").and_then(|v| v.as_i64()),
        Some(42)
    );
    assert!(object.get("storage_total_bytes").is_none());
    assert!(object.get("storage_available_bytes").is_none());
    assert!(object.get("uptime_ratio_per_mille").is_none());
    assert!(object.get("challenge_pass_ratio_per_mille").is_none());
    assert!(object.get("load_ratio_per_mille").is_none());
    assert!(object.get("p50_read_latency_ms").is_none());
}

#[test]
fn signed_peer_record_round_trips_with_discovery_sources() {
    let record = SignedPeerRecord {
        record: PeerRecord {
            peer_id: "12D3KooWExample".to_string(),
            node_id: "node-a".to_string(),
            world_id: "world-a".to_string(),
            network_id: "network-a".to_string(),
            node_role: PeerNodeRole::ValidatorCore.as_str().to_string(),
            deployment_mode: PeerDeploymentMode::ValidatorHidden,
            reachability_class: PeerReachabilityClass::Private,
            direct_addrs: vec!["/ip4/127.0.0.1/tcp/4101".to_string()],
            hole_punch_addrs: Vec::new(),
            relay_addrs: vec!["/dns4/relay.example/tcp/443".to_string()],
            discovery_sources: vec![
                PeerDiscoverySource::StaticBootstrap,
                PeerDiscoverySource::Dht,
            ],
            capability_lanes: vec![NetworkLane::ConsensusGossip, NetworkLane::Control],
            source_operator: None,
            source_asn: None,
            published_at_ms: 42,
            ttl_ms: 60_000,
        },
        identity_public_key_protobuf_hex: "abcd".to_string(),
        signature_hex: "deadbeef".to_string(),
        publication: None,
    };

    let encoded = serde_json::to_string(&record).expect("serialize");
    let decoded: SignedPeerRecord = serde_json::from_str(encoded.as_str()).expect("deserialize");
    assert_eq!(decoded, record);

    let mut legacy_value = serde_json::to_value(&record).expect("serialize v1 record");
    legacy_value
        .as_object_mut()
        .expect("signed record object")
        .remove("publication");
    let decoded: SignedPeerRecord =
        serde_json::from_value(legacy_value).expect("legacy record without publication");
    assert_eq!(decoded.publication, None);
    let encoded = serde_json::to_value(decoded).expect("serialize legacy record");
    assert!(encoded.get("publication").is_none());
}

#[test]
fn publication_v2_rejects_unknown_version_zero_sequence_and_unknown_state() {
    let unknown_version = PeerRecordPublicationV2 {
        schema_version: 3,
        sequence: 1,
        state: PeerRecordPublicationStateV2::Live,
    };
    assert_eq!(
        unknown_version.validate(),
        Err("unsupported peer record publication schema version")
    );

    let zero_sequence = PeerRecordPublicationV2 {
        schema_version: 2,
        sequence: 0,
        state: PeerRecordPublicationStateV2::Live,
    };
    assert_eq!(
        zero_sequence.validate(),
        Err("peer record publication sequence must be positive")
    );

    let unknown_state = r#"{"schema_version":2,"sequence":1,"state":"unknown_state"}"#;
    assert!(
        serde_json::from_str::<PeerRecordPublicationV2>(unknown_state)
            .unwrap_err()
            .to_string()
            .contains("unknown variant")
    );

    let unknown_field = r#"{"schema_version":2,"sequence":1,"state":"live","extension":true}"#;
    assert!(
        serde_json::from_str::<PeerRecordPublicationV2>(unknown_field)
            .unwrap_err()
            .to_string()
            .contains("unknown field")
    );
}

#[test]
fn signed_peer_record_v2_accepts_tombstone_state_on_the_existing_wire_shape() {
    let tombstone = r#"{
        "record": {
            "peer_id": "12D3KooWExample",
            "node_id": "node-a",
            "world_id": "world-a",
            "network_id": "network-a",
            "node_role": "validator_core",
            "deployment_mode": "private",
            "reachability_class": "private",
            "direct_addrs": [],
            "hole_punch_addrs": [],
            "relay_addrs": [],
            "discovery_sources": [],
            "capability_lanes": [],
            "source_operator": null,
            "source_asn": null,
            "published_at_ms": 42,
            "ttl_ms": 60000
        },
        "identity_public_key_protobuf_hex": "abcd",
        "signature_hex": "deadbeef",
        "publication": {"schema_version": 2, "sequence": 2, "state": "tombstone"}
    }"#;

    let decoded: SignedPeerRecord =
        serde_json::from_str(tombstone).expect("V2 tombstones use the existing envelope");
    assert_eq!(
        decoded
            .publication
            .as_ref()
            .map(|publication| publication.sequence),
        Some(2)
    );
    let encoded = serde_json::to_value(&decoded).expect("serialize tombstone");
    assert_eq!(
        encoded
            .get("publication")
            .and_then(|value| value.get("state"))
            .and_then(serde_json::Value::as_str),
        Some("tombstone")
    );
    let publication = decoded.publication.as_ref().expect("V2 publication");
    assert!(publication.validate_for_record(&decoded.record).is_ok());
    let mut invalid_record = decoded.record.clone();
    invalid_record
        .relay_addrs
        .push("/dns4/relay.example/tcp/443".to_string());
    assert_eq!(
        publication.validate_for_record(&invalid_record),
        Err("peer record tombstone must not contain transport addresses")
    );
}

#[test]
fn peer_record_policy_accepts_legacy_role_labels() {
    let record = PeerRecord {
        peer_id: "12D3KooWExample".to_string(),
        node_id: "node-a".to_string(),
        world_id: "world-a".to_string(),
        network_id: "network-a".to_string(),
        node_role: "storage".to_string(),
        deployment_mode: PeerDeploymentMode::Private,
        reachability_class: PeerReachabilityClass::Private,
        direct_addrs: Vec::new(),
        hole_punch_addrs: Vec::new(),
        relay_addrs: Vec::new(),
        discovery_sources: vec![PeerDiscoverySource::Dht],
        capability_lanes: Vec::new(),
        source_operator: None,
        source_asn: None,
        published_at_ms: 1,
        ttl_ms: 1_000,
    };
    assert_eq!(record.parsed_node_role(), Ok(PeerNodeRole::FullStorage));
    assert!(record.validate_policy().is_ok());
}

#[test]
fn peer_record_policy_rejects_public_validator_core_direct_surface() {
    let record = PeerRecord {
        peer_id: "12D3KooWExample".to_string(),
        node_id: "node-a".to_string(),
        world_id: "world-a".to_string(),
        network_id: "network-a".to_string(),
        node_role: PeerNodeRole::ValidatorCore.as_str().to_string(),
        deployment_mode: PeerDeploymentMode::Public,
        reachability_class: PeerReachabilityClass::Public,
        direct_addrs: vec!["/ip4/127.0.0.1/tcp/4101".to_string()],
        hole_punch_addrs: Vec::new(),
        relay_addrs: Vec::new(),
        discovery_sources: vec![PeerDiscoverySource::Dht],
        capability_lanes: Vec::new(),
        source_operator: None,
        source_asn: None,
        published_at_ms: 1,
        ttl_ms: 1_000,
    };
    assert_eq!(
        record.validate_policy(),
        Err("node_role=validator_core cannot use deployment_mode=public".to_string())
    );
    let mut hybrid_with_direct = record;
    hybrid_with_direct.deployment_mode = PeerDeploymentMode::Hybrid;
    assert_eq!(
        hybrid_with_direct.validate_policy(),
        Err("node_role=validator_core cannot advertise direct_addrs".to_string())
    );
}

#[test]
fn peer_record_defaults_capability_lanes_from_role() {
    let record = PeerRecord {
        peer_id: "12D3KooWExample".to_string(),
        node_id: "node-a".to_string(),
        world_id: "world-a".to_string(),
        network_id: "network-a".to_string(),
        node_role: PeerNodeRole::FullStorage.as_str().to_string(),
        deployment_mode: PeerDeploymentMode::Private,
        reachability_class: PeerReachabilityClass::Private,
        direct_addrs: Vec::new(),
        hole_punch_addrs: Vec::new(),
        relay_addrs: Vec::new(),
        discovery_sources: vec![PeerDiscoverySource::Dht],
        capability_lanes: Vec::new(),
        source_operator: None,
        source_asn: None,
        published_at_ms: 1,
        ttl_ms: 1_000,
    };
    assert!(record.supports_lane(NetworkLane::Sync));
    assert!(record.supports_lane(NetworkLane::BlobState));
    assert!(record.supports_lane(NetworkLane::Control));
}

#[test]
fn observer_light_defaults_to_non_serving_capabilities() {
    let record = PeerRecord {
        peer_id: "12D3KooWExample".to_string(),
        node_id: "node-a".to_string(),
        world_id: "world-a".to_string(),
        network_id: "network-a".to_string(),
        node_role: PeerNodeRole::ObserverLight.as_str().to_string(),
        deployment_mode: PeerDeploymentMode::Private,
        reachability_class: PeerReachabilityClass::Private,
        direct_addrs: Vec::new(),
        hole_punch_addrs: Vec::new(),
        relay_addrs: Vec::new(),
        discovery_sources: vec![PeerDiscoverySource::Dht],
        capability_lanes: Vec::new(),
        source_operator: None,
        source_asn: None,
        published_at_ms: 1,
        ttl_ms: 1_000,
    };
    assert!(record.supports_lane(NetworkLane::ConsensusGossip));
    assert!(record.supports_lane(NetworkLane::Control));
    assert!(!record.supports_lane(NetworkLane::Sync));
    assert!(!record.supports_lane(NetworkLane::BlobState));
}

#[test]
fn peer_record_policy_rejects_non_control_capability_for_relay() {
    let record = PeerRecord {
        peer_id: "12D3KooWExample".to_string(),
        node_id: "node-a".to_string(),
        world_id: "world-a".to_string(),
        network_id: "network-a".to_string(),
        node_role: PeerNodeRole::Relay.as_str().to_string(),
        deployment_mode: PeerDeploymentMode::Public,
        reachability_class: PeerReachabilityClass::Public,
        direct_addrs: Vec::new(),
        hole_punch_addrs: Vec::new(),
        relay_addrs: Vec::new(),
        discovery_sources: vec![PeerDiscoverySource::Dht],
        capability_lanes: vec![NetworkLane::Control, NetworkLane::Sync],
        source_operator: None,
        source_asn: None,
        published_at_ms: 1,
        ttl_ms: 1_000,
    };
    assert_eq!(
        record.validate_policy(),
        Err("node_role=relay can only advertise control capability".to_string())
    );
}

#[test]
fn peer_record_policy_rejects_observer_data_service_capabilities() {
    let record = PeerRecord {
        peer_id: "12D3KooWExample".to_string(),
        node_id: "node-a".to_string(),
        world_id: "world-a".to_string(),
        network_id: "network-a".to_string(),
        node_role: PeerNodeRole::ObserverLight.as_str().to_string(),
        deployment_mode: PeerDeploymentMode::Private,
        reachability_class: PeerReachabilityClass::Private,
        direct_addrs: Vec::new(),
        hole_punch_addrs: Vec::new(),
        relay_addrs: Vec::new(),
        discovery_sources: vec![PeerDiscoverySource::Dht],
        capability_lanes: vec![NetworkLane::Control, NetworkLane::Sync],
        source_operator: None,
        source_asn: None,
        published_at_ms: 1,
        ttl_ms: 1_000,
    };
    assert_eq!(
        record.validate_policy(),
        Err(
            "node_role=observer_light cannot advertise sync/blob_state service capability"
                .to_string()
        )
    );
}
#[test]
fn peer_record_signed_expiry_is_checked_and_bounded() {
    let mut record = {
        PeerRecord {
            peer_id: "peer".into(),
            node_id: "node".into(),
            world_id: "world".into(),
            network_id: "network".into(),
            node_role: "observer_light".into(),
            deployment_mode: PeerDeploymentMode::Private,
            reachability_class: PeerReachabilityClass::Private,
            direct_addrs: vec![],
            hole_punch_addrs: vec![],
            relay_addrs: vec![],
            discovery_sources: vec![],
            capability_lanes: vec![],
            source_operator: None,
            source_asn: None,
            published_at_ms: 1_000,
            ttl_ms: 1,
        }
    };
    assert_eq!(record.expires_at_ms().unwrap(), 1_001);
    for (published, ttl) in [(-1, 1), (0, 0), (0, -1), (0, 3_600_001), (i64::MAX, 1)] {
        record.published_at_ms = published;
        record.ttl_ms = ttl;
        assert!(
            record
                .expires_at_ms()
                .unwrap_err()
                .starts_with("peer record ")
        );
        assert!(
            record
                .validate_policy()
                .unwrap_err()
                .starts_with("peer record ")
        );
    }
    record.published_at_ms = 0;
    record.ttl_ms = 3_600_000;
    assert_eq!(record.expires_at_ms().unwrap(), 3_600_000);
    assert!(record.validate_policy().is_ok());
}

#[test]
fn duration_millis_to_i64_saturating_clamps_on_overflow() {
    assert_eq!(
        super::duration_millis_to_i64_saturating(std::time::Duration::from_secs(u64::MAX)),
        i64::MAX
    );
}
