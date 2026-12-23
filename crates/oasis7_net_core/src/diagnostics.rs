//! Transport-agnostic network traffic, reachability, resource-budget, discovery-work, peer-health, and peer-record receiver contracts.

use std::collections::BTreeMap;
use std::path::PathBuf;
#[cfg(not(target_arch = "wasm32"))]
use std::time::{SystemTime, UNIX_EPOCH};

use oasis7_proto::distributed_dht::PeerDiscoverySource;
use oasis7_proto::p2p_resource_budget::P2pResourceBudgetLimits;
use serde::{Deserialize, Serialize};

pub const MAX_DISCOVERY_IDS: usize = 128;
pub const MAX_DISCOVERY_LIST_BYTES: usize = 16 * 1024;
pub const MAX_PROXY_ATTEMPTS: usize = 4;
pub const MAX_DISCOVERY_INFLIGHT: usize = 32;
pub const MAX_DISCOVERY_WINDOW_STARTS: usize = 128;
pub const MAX_COOLDOWN_ENTRIES: usize = 1024;

fn default_observed_since_unix_ms() -> i64 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|d| i64::try_from(d.as_millis()).ok())
            .unwrap_or(0)
    }
    #[cfg(target_arch = "wasm32")]
    {
        0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceBudgetRejection {
    ConnectionTotal,
    PendingTotal,
    PendingInbound,
    PendingOutbound,
    PerPeer,
    HandshakeDeadline,
    BytesIn,
    BytesOut,
    BytesTotal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionBudgetSnapshot {
    pub total: u32,
    pub established: u32,
    pub pending: u32,
    pub pending_inbound_unknown: u32,
    pub pending_outbound: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceByteCounts {
    pub inbound: u64,
    pub outbound: u64,
    pub total: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceByteBudgetSnapshot {
    pub actual_bytes: ResourceByteCounts,
    pub uncertain_charge_bytes: ResourceByteCounts,
    pub charged_bytes: ResourceByteCounts,
    pub reserved_bytes: ResourceByteCounts,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceBudgetSnapshot {
    pub profile: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limits: Option<P2pResourceBudgetLimits>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connections: Option<ConnectionBudgetSnapshot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes: Option<ResourceByteBudgetSnapshot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_rejection: Option<ResourceBudgetRejection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_attempt_delay_ms: Option<u64>,
}

impl Default for ResourceBudgetSnapshot {
    fn default() -> Self {
        Self {
            profile: "legacy".into(),
            limits: None,
            instance_id: None,
            connections: None,
            bytes: None,
            last_rejection: None,
            next_attempt_delay_ms: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveryWorkMetricsSnapshot {
    pub admitted: u64,
    pub rejected_window: u64,
    pub rejected_inflight: u64,
    pub inflight: usize,
    pub window_starts: usize,
    pub max_window_starts: usize,
    pub window_ms: u64,
    pub max_inflight: usize,
    pub max_proxy_attempts: usize,
    pub max_list_ids: usize,
    pub max_list_bytes: usize,
    pub max_cooldown_entries: usize,
}

impl Default for DiscoveryWorkMetricsSnapshot {
    fn default() -> Self {
        Self {
            admitted: 0,
            rejected_window: 0,
            rejected_inflight: 0,
            inflight: 0,
            window_starts: 0,
            max_window_starts: MAX_DISCOVERY_WINDOW_STARTS,
            window_ms: 60_000,
            max_inflight: MAX_DISCOVERY_INFLIGHT,
            max_proxy_attempts: MAX_PROXY_ATTEMPTS,
            max_list_ids: MAX_DISCOVERY_IDS,
            max_list_bytes: MAX_DISCOVERY_LIST_BYTES,
            max_cooldown_entries: MAX_COOLDOWN_ENTRIES,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TrafficDirectionMetricsSnapshot {
    pub messages: u64,
    pub payload_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TrafficLaneMetricsSnapshot {
    pub inbound: TrafficDirectionMetricsSnapshot,
    pub outbound: TrafficDirectionMetricsSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct WireByteDirectionMetricsSnapshot {
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct WireByteLaneMetricsSnapshot {
    pub inbound: WireByteDirectionMetricsSnapshot,
    pub outbound: WireByteDirectionMetricsSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Libp2pControlPlaneMetricsSnapshot {
    pub units: String,
    pub total_events: u64,
    pub by_kind: BTreeMap<String, u64>,
    pub wire_scope: String,
    pub excludes_transport_overhead: bool,
    pub wire_bytes: WireByteLaneMetricsSnapshot,
}

impl Default for Libp2pControlPlaneMetricsSnapshot {
    fn default() -> Self {
        Self {
            units: "events".to_string(),
            total_events: 0,
            by_kind: BTreeMap::new(),
            wire_scope: "substream_wire_bytes_minus_application_payload".to_string(),
            excludes_transport_overhead: true,
            wire_bytes: WireByteLaneMetricsSnapshot::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Libp2pTrafficMetricsSnapshot {
    #[serde(default)]
    pub resource_budget: ResourceBudgetSnapshot,
    #[serde(default)]
    pub discovery_work: DiscoveryWorkMetricsSnapshot,
    pub observed_since_unix_ms: i64,
    pub scope: String,
    pub excludes_transport_overhead: bool,
    pub excludes_kademlia_control_plane: bool,
    pub excludes_gossipsub_mesh_fanout: bool,
    pub totals: TrafficLaneMetricsSnapshot,
    pub wire_totals: WireByteLaneMetricsSnapshot,
    pub gossip: TrafficLaneMetricsSnapshot,
    pub request: TrafficLaneMetricsSnapshot,
    pub response: TrafficLaneMetricsSnapshot,
    pub control_plane: Libp2pControlPlaneMetricsSnapshot,
    pub by_topic: BTreeMap<String, TrafficLaneMetricsSnapshot>,
    pub by_protocol: BTreeMap<String, TrafficLaneMetricsSnapshot>,
}

impl Default for Libp2pTrafficMetricsSnapshot {
    fn default() -> Self {
        Self {
            discovery_work: Default::default(),
            resource_budget: Default::default(),
            observed_since_unix_ms: default_observed_since_unix_ms(),
            scope: "application_payload_with_substream_wire_bytes".to_string(),
            excludes_transport_overhead: true,
            excludes_kademlia_control_plane: true,
            excludes_gossipsub_mesh_fanout: true,
            totals: TrafficLaneMetricsSnapshot::default(),
            wire_totals: WireByteLaneMetricsSnapshot::default(),
            gossip: TrafficLaneMetricsSnapshot::default(),
            request: TrafficLaneMetricsSnapshot::default(),
            response: TrafficLaneMetricsSnapshot::default(),
            control_plane: Libp2pControlPlaneMetricsSnapshot::default(),
            by_topic: BTreeMap::new(),
            by_protocol: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveHolePunchState {
    Unknown,
    Viable,
    Blocked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveAutoNatStatus {
    Unknown,
    Public,
    Private,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LivePublicPortReachability {
    Unknown,
    Reachable,
    Unreachable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveTransportKind {
    Direct,
    HolePunched,
    RelayReserved,
}

impl LiveTransportKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::HolePunched => "hole_punched",
            Self::RelayReserved => "relay_reserved",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveTransportTransition {
    pub from_kind: Option<LiveTransportKind>,
    pub to_kind: Option<LiveTransportKind>,
    pub at_unix_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LiveTransportTransitionCounters {
    pub direct_to_hole_punched: u64,
    pub direct_to_relay_reserved: u64,
    pub hole_punched_to_direct: u64,
    pub hole_punched_to_relay_reserved: u64,
    pub relay_reserved_to_direct: u64,
    pub relay_reserved_to_hole_punched: u64,
    pub selected_kind_change_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Libp2pReachabilitySnapshot {
    pub active_transport_kind: Option<LiveTransportKind>,
    pub active_transport_kind_since_unix_ms: Option<i64>,
    pub last_transport_transition: Option<LiveTransportTransition>,
    pub transport_transition_counters: LiveTransportTransitionCounters,
    pub active_direct_path_count: usize,
    pub active_hole_punch_path_count: usize,
    pub active_relay_path_count: usize,
    pub relay_reservation_active: bool,
    pub hole_punch_state: LiveHolePunchState,
    pub autonat_status: LiveAutoNatStatus,
    pub public_port_reachability: LivePublicPortReachability,
    pub observed_public_addr: Option<String>,
    pub confirmed_external_direct_addrs: Vec<String>,
}

impl Default for Libp2pReachabilitySnapshot {
    fn default() -> Self {
        Self {
            active_transport_kind: None,
            active_transport_kind_since_unix_ms: None,
            last_transport_transition: None,
            transport_transition_counters: LiveTransportTransitionCounters::default(),
            active_direct_path_count: 0,
            active_hole_punch_path_count: 0,
            active_relay_path_count: 0,
            relay_reservation_active: false,
            hole_punch_state: LiveHolePunchState::Unknown,
            autonat_status: LiveAutoNatStatus::Unknown,
            public_port_reachability: LivePublicPortReachability::Unknown,
            observed_public_addr: None,
            confirmed_external_direct_addrs: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PeerManagerHealthStatus {
    Active,
    Candidate,
    Suspect,
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeerManagerHealthIssue {
    MissingPeerRecord,
    DiscoveryIndependenceUnverified,
    SingleSourceDiscovery {
        observed_sources: usize,
        required_sources: usize,
    },
    InsufficientActiveDiscoverySources {
        observed_sources: usize,
        required_sources: usize,
    },
    Ipv4SubnetConcentration {
        subnet: String,
        peers_in_bucket: usize,
        active_peer_count: usize,
        limit_per_mille: u16,
    },
    Ipv4SubnetActivePeerLimit {
        subnet: String,
        peers_in_bucket: usize,
        active_peer_count: usize,
        max_active_peers: usize,
    },
    RelayDomainConcentration {
        relay_domain: String,
        peers_in_bucket: usize,
        active_peer_count: usize,
        limit_per_mille: u16,
    },
    OperatorConcentration {
        source_operator: String,
        peers_in_bucket: usize,
        active_peer_count: usize,
        limit_per_mille: u16,
    },
    AsnConcentration {
        source_asn: String,
        peers_in_bucket: usize,
        active_peer_count: usize,
        limit_per_mille: u16,
    },
    RelayBudgetExceeded {
        relayed_active_peers: usize,
        active_peer_count: usize,
        limit_per_mille: u16,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerManagerPeerHealth {
    pub peer_id: String,
    pub status: PeerManagerHealthStatus,
    pub issues: Vec<PeerManagerHealthIssue>,
    pub discovery_sources: Vec<PeerDiscoverySource>,
    pub active_path_kind: Option<String>,
    pub source_operator: Option<String>,
    pub source_asn: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerManagerBlockArtifact {
    pub peer_id: String,
    pub status: PeerManagerHealthStatus,
    pub issues: Vec<PeerManagerHealthIssue>,
    pub active_path_kind: Option<String>,
    pub source_operator: Option<String>,
    pub source_asn: Option<String>,
    pub first_blocked_at_ms: i64,
    pub last_blocked_at_ms: i64,
    pub last_cleared_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerRecordPublicationTransition {
    Withdraw,
    Resume,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerRecordReceiverMode {
    /// Preserve legacy V1 and V2 acceptance without a persistent floor.
    Legacy,
    /// Accept V1 until a peer's first V2 record is durably recorded.
    DurableCompatible,
    /// Accept only signed V2 peer records.
    V2Only,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerRecordReceiverConfig {
    pub mode: PeerRecordReceiverMode,
    /// Stable directory used by explicit initialization and open-existing startup.
    pub directory: Option<PathBuf>,
}

impl Default for PeerRecordReceiverConfig {
    fn default() -> Self {
        Self {
            mode: PeerRecordReceiverMode::Legacy,
            directory: None,
        }
    }
}

impl Libp2pReachabilitySnapshot {
    pub fn has_live_signal(&self) -> bool {
        self.relay_reservation_active
            || !matches!(self.hole_punch_state, LiveHolePunchState::Unknown)
            || !matches!(self.autonat_status, LiveAutoNatStatus::Unknown)
            || !matches!(
                self.public_port_reachability,
                LivePublicPortReachability::Unknown
            )
            || self.active_transport_kind.is_some()
    }

    pub fn has_stable_signal(&self) -> bool {
        self.relay_reservation_active
            || matches!(self.hole_punch_state, LiveHolePunchState::Viable)
            || !matches!(self.autonat_status, LiveAutoNatStatus::Unknown)
            || !matches!(
                self.public_port_reachability,
                LivePublicPortReachability::Unknown
            )
            || self.active_transport_kind.is_some()
    }
}

/// Transport-agnostic traffic metrics snapshot provider so L3 node-ops crates do not depend on `Libp2pReplicationNetwork`.
pub trait TrafficMetricsSource {
    fn traffic_metrics_snapshot(&self) -> Libp2pTrafficMetricsSnapshot;
}

impl<T: TrafficMetricsSource + ?Sized> TrafficMetricsSource for &T {
    fn traffic_metrics_snapshot(&self) -> Libp2pTrafficMetricsSnapshot {
        (**self).traffic_metrics_snapshot()
    }
}

impl<T: TrafficMetricsSource + ?Sized> TrafficMetricsSource for std::sync::Arc<T> {
    fn traffic_metrics_snapshot(&self) -> Libp2pTrafficMetricsSnapshot {
        (**self).traffic_metrics_snapshot()
    }
}

/// Derives the canonical Base58 Ed25519 libp2p `PeerId` (`12D3KooW...`) from a 32-byte hex secret key
/// using the libp2p identity-multihash protobuf encoding (`[0x00, 0x24, 0x08, 0x01, 0x12, 0x20, pubkey..]`)
/// without pulling in the `libp2p` transport stack.
pub fn derive_ed25519_libp2p_peer_id(private_key_hex: &str) -> Result<String, String> {
    let raw = hex::decode(private_key_hex).map_err(|_| {
        "node.private_key must be valid hex for libp2p identity derivation".to_string()
    })?;
    let secret: [u8; 32] = raw.try_into().map_err(|_| {
        "failed to derive libp2p identity keypair: expected 32-byte Ed25519 secret key".to_string()
    })?;
    let signing = ed25519_dalek::SigningKey::from_bytes(&secret);
    let pubkey = signing.verifying_key().to_bytes();
    let mut multihash = [0u8; 38];
    multihash[..6].copy_from_slice(&[0x00, 0x24, 0x08, 0x01, 0x12, 0x20]);
    multihash[6..].copy_from_slice(&pubkey);
    Ok(bs58::encode(multihash).into_string())
}

#[cfg(test)]
mod peer_id_tests {
    use super::derive_ed25519_libp2p_peer_id;

    #[test]
    fn derive_ed25519_libp2p_peer_id_matches_rfc8032_identity_multihash() {
        let actual = derive_ed25519_libp2p_peer_id(
            "11223344556677889900aabbccddeeff00112233445566778899aabbccddeeff",
        )
        .expect("valid hex key");
        assert_eq!(
            actual,
            "12D3KooWKUc2GALCBNDeMYXfYqMkFz3USZhCsrgQTnPaor3G4uYY"
        );
        assert!(actual.starts_with("12D3KooW"));
    }
}
