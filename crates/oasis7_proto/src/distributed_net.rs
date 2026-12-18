//! Distributed network adapter abstractions (libp2p-ready).

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::distributed_dht::PeerNodeRole;

pub const DEFAULT_SUBSCRIPTION_INBOX_MAX_MESSAGES: usize = 1024;
pub const CONSENSUS_LANE_SUBSCRIPTION_INBOX_MAX_MESSAGES: usize = 256;
pub const SYNC_LANE_SUBSCRIPTION_INBOX_MAX_MESSAGES: usize = 1024;
pub const BLOB_STATE_LANE_SUBSCRIPTION_INBOX_MAX_MESSAGES: usize = 128;
pub const CONTROL_LANE_SUBSCRIPTION_INBOX_MAX_MESSAGES: usize = 64;
/// A legacy JSON byte-array can encode each input byte as `255,`.
pub const FETCH_BLOB_LEGACY_JSON_MAX_ENCODED_BYTES_PER_RAW_BYTE: usize = 4;
/// Conservative envelope reserve for `FetchBlobResponse` fields and future
/// compatible metadata.
pub const FETCH_BLOB_LEGACY_JSON_RESPONSE_FIXED_OVERHEAD: usize = 1024;
/// Stable `/1.0.0` wire contract used by already-deployed peers.
pub const FETCH_BLOB_MAX_RAW_CHUNK_BYTES: usize = 2 * 1024 * 1024;
/// Per-peer fetch-blob response egress window, sized from the stable wire chunk
/// so operational accounting cannot silently narrow the protocol contract.
pub const FETCH_BLOB_RESPONSE_BYTES_PER_WINDOW: usize = FETCH_BLOB_MAX_RAW_CHUNK_BYTES
    * FETCH_BLOB_LEGACY_JSON_MAX_ENCODED_BYTES_PER_RAW_BYTE
    + FETCH_BLOB_LEGACY_JSON_RESPONSE_FIXED_OVERHEAD;
/// Preserve the original aggregate concurrency of eight complete peer windows.
pub const FETCH_BLOB_GLOBAL_RESPONSE_FULL_PEER_WINDOWS: usize = 8;
pub const FETCH_BLOB_GLOBAL_RESPONSE_BYTES_PER_WINDOW: usize =
    FETCH_BLOB_RESPONSE_BYTES_PER_WINDOW * FETCH_BLOB_GLOBAL_RESPONSE_FULL_PEER_WINDOWS;
pub const FETCH_BLOB_RESPONSE_WINDOW_MS: i64 = 60_000;
pub const FETCH_BLOB_RESPONSE_BUDGET_MAX_PEERS: usize = 256;

pub fn fetch_blob_legacy_json_encoded_upper_bound(raw_bytes: usize) -> usize {
    raw_bytes
        .saturating_mul(FETCH_BLOB_LEGACY_JSON_MAX_ENCODED_BYTES_PER_RAW_BYTE)
        .saturating_add(FETCH_BLOB_LEGACY_JSON_RESPONSE_FIXED_OVERHEAD)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkLane {
    ConsensusGossip,
    Sync,
    BlobState,
    Control,
}

impl NetworkLane {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ConsensusGossip => "consensus_gossip",
            Self::Sync => "sync",
            Self::BlobState => "blob_state",
            Self::Control => "control",
        }
    }

    pub fn qos_class(self) -> NetworkLaneQosClass {
        match self {
            Self::ConsensusGossip => NetworkLaneQosClass::LowJitter,
            Self::Sync => NetworkLaneQosClass::RecoverableBulk,
            Self::BlobState => NetworkLaneQosClass::RateLimitedBulk,
            Self::Control => NetworkLaneQosClass::HighPriorityControl,
        }
    }

    pub fn default_subscription_inbox_messages(self) -> usize {
        match self {
            Self::ConsensusGossip => CONSENSUS_LANE_SUBSCRIPTION_INBOX_MAX_MESSAGES,
            Self::Sync => SYNC_LANE_SUBSCRIPTION_INBOX_MAX_MESSAGES,
            Self::BlobState => BLOB_STATE_LANE_SUBSCRIPTION_INBOX_MAX_MESSAGES,
            Self::Control => CONTROL_LANE_SUBSCRIPTION_INBOX_MAX_MESSAGES,
        }
    }

    pub fn allows_role(self, role: PeerNodeRole, operation: NetworkLaneOperation) -> bool {
        match self {
            Self::ConsensusGossip => match operation {
                NetworkLaneOperation::Publish => {
                    matches!(role, PeerNodeRole::ValidatorCore | PeerNodeRole::Sentry)
                }
                NetworkLaneOperation::Subscribe => !matches!(role, PeerNodeRole::Relay),
                NetworkLaneOperation::Request | NetworkLaneOperation::Serve => false,
            },
            Self::Sync => match operation {
                NetworkLaneOperation::Publish
                | NetworkLaneOperation::Subscribe
                | NetworkLaneOperation::Request => !matches!(role, PeerNodeRole::Relay),
                NetworkLaneOperation::Serve => matches!(
                    role,
                    PeerNodeRole::ValidatorCore | PeerNodeRole::Sentry | PeerNodeRole::FullStorage
                ),
            },
            Self::BlobState => match operation {
                NetworkLaneOperation::Request => !matches!(role, PeerNodeRole::Relay),
                NetworkLaneOperation::Publish
                | NetworkLaneOperation::Subscribe
                | NetworkLaneOperation::Serve => matches!(
                    role,
                    PeerNodeRole::ValidatorCore | PeerNodeRole::Sentry | PeerNodeRole::FullStorage
                ),
            },
            Self::Control => true,
        }
    }
}

impl std::fmt::Display for NetworkLane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkLaneQosClass {
    LowJitter,
    RecoverableBulk,
    RateLimitedBulk,
    HighPriorityControl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NetworkLaneOperation {
    Publish,
    Subscribe,
    Request,
    Serve,
}

pub fn classify_network_topic(topic: &str) -> Option<NetworkLane> {
    let topic = topic.trim();
    if topic.is_empty() {
        return None;
    }
    if topic.ends_with(".consensus.proposal")
        || topic.ends_with(".consensus.attestation")
        || topic.ends_with(".consensus.commit")
    {
        return Some(NetworkLane::ConsensusGossip);
    }
    if topic.ends_with(".replication") {
        return Some(NetworkLane::Sync);
    }
    if topic.ends_with(".feedback.announce") {
        return Some(NetworkLane::BlobState);
    }
    None
}

pub fn classify_network_protocol(protocol: &str) -> Option<NetworkLane> {
    let protocol = protocol.trim();
    if protocol.is_empty() {
        return None;
    }
    if protocol.starts_with("/aw/node/replication/fetch-commit/") {
        return Some(NetworkLane::Sync);
    }
    if protocol.starts_with("/aw/node/replication/fetch-blob/") {
        return Some(NetworkLane::BlobState);
    }
    if protocol.starts_with("/aw/rr/1.0.0/") {
        return Some(NetworkLane::Control);
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkMessage {
    pub topic: String,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkRequest {
    pub protocol: String,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkResponse {
    pub payload: Vec<u8>,
}

pub type NetworkHandler<E> = Box<dyn Fn(&[u8]) -> Result<Vec<u8>, E> + Send + Sync>;
pub type NetworkAdmission<E> = Box<dyn Fn(&[u8]) -> Result<(), E> + Send + Sync>;
pub type ContextNetworkHandler<E> =
    Box<dyn Fn(&NetworkRequestContext, &[u8]) -> Result<Vec<u8>, E> + Send + Sync>;

#[derive(Clone, Debug)]
pub struct NetworkRequestContext {
    deadline: Instant,
    cancelled: Arc<AtomicBool>,
}

impl NetworkRequestContext {
    pub fn new(deadline: Instant, cancelled: Arc<AtomicBool>) -> Self {
        Self {
            deadline,
            cancelled,
        }
    }

    pub fn deadline(&self) -> Instant {
        self.deadline
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire) || Instant::now() >= self.deadline
    }

    pub fn check_cancelled<E>(&self, error: impl FnOnce() -> E) -> Result<(), E> {
        if self.is_cancelled() {
            Err(error())
        } else {
            Ok(())
        }
    }
}
pub type SubscriptionInbox = Arc<Mutex<HashMap<String, Vec<Vec<u8>>>>>;

pub trait DistributedNetwork<E: 'static> {
    fn publish(&self, topic: &str, payload: &[u8]) -> Result<(), E>;
    fn publish_best_effort(&self, topic: &str, payload: &[u8]) -> Result<(), E> {
        self.publish(topic, payload)
    }
    fn subscribe(&self, topic: &str) -> Result<NetworkSubscription, E>;
    fn request(&self, protocol: &str, payload: &[u8]) -> Result<Vec<u8>, E>;
    fn connected_peer_ids(&self) -> Vec<String> {
        Vec::new()
    }
    fn known_peer_ids(&self) -> Vec<String> {
        self.connected_peer_ids()
    }
    fn configured_static_bootstrap_peer_ids(&self) -> Vec<String> {
        Vec::new()
    }
    fn request_with_providers(
        &self,
        protocol: &str,
        payload: &[u8],
        _providers: &[String],
    ) -> Result<Vec<u8>, E> {
        self.request(protocol, payload)
    }
    fn request_with_providers_budget(
        &self,
        protocol: &str,
        payload: &[u8],
        providers: &[String],
        _request_timeout_ms: u64,
        _retry_budget_ms: u64,
    ) -> Result<Vec<u8>, E> {
        if providers.is_empty() {
            return self.request(protocol, payload);
        }
        self.request_with_providers(protocol, payload, providers)
    }
    fn register_handler(&self, protocol: &str, handler: NetworkHandler<E>) -> Result<(), E>;
    fn register_handler_with_admission(
        &self,
        protocol: &str,
        admission: NetworkAdmission<E>,
        handler: NetworkHandler<E>,
    ) -> Result<(), E> {
        self.register_handler(
            protocol,
            Box::new(move |payload| {
                admission(payload)?;
                handler(payload)
            }),
        )
    }

    fn register_context_handler_with_admission(
        &self,
        protocol: &str,
        admission: NetworkAdmission<E>,
        handler: ContextNetworkHandler<E>,
    ) -> Result<(), E> {
        self.register_handler_with_admission(
            protocol,
            admission,
            Box::new(move |payload| {
                let context = NetworkRequestContext::new(
                    Instant::now() + std::time::Duration::from_secs(30),
                    Arc::new(AtomicBool::new(false)),
                );
                handler(&context, payload)
            }),
        )
    }
}

#[derive(Debug, Clone)]
pub struct NetworkSubscription {
    topic: String,
    inbox: SubscriptionInbox,
    max_inbox_messages: usize,
}

impl NetworkSubscription {
    pub fn new(topic: String, inbox: SubscriptionInbox) -> Self {
        Self::with_max_inbox_messages(topic, inbox, DEFAULT_SUBSCRIPTION_INBOX_MAX_MESSAGES)
    }

    pub fn with_max_inbox_messages(
        topic: String,
        inbox: SubscriptionInbox,
        max_inbox_messages: usize,
    ) -> Self {
        Self {
            topic,
            inbox,
            max_inbox_messages: max_inbox_messages.max(1),
        }
    }

    pub fn topic(&self) -> &str {
        &self.topic
    }

    pub fn max_inbox_messages(&self) -> usize {
        self.max_inbox_messages
    }

    pub fn drain(&self) -> Vec<Vec<u8>> {
        let mut inbox = self.inbox.lock().expect("lock inbox");
        inbox.remove(&self.topic).unwrap_or_default()
    }
}

pub fn push_bounded_inbox_message(
    inbox: &SubscriptionInbox,
    topic: &str,
    payload: Vec<u8>,
    max_inbox_messages: usize,
) {
    let max_inbox_messages = max_inbox_messages.max(1);
    let mut inbox = inbox.lock().expect("lock inbox");
    let entries = inbox.entry(topic.to_string()).or_default();
    entries.push(payload);
    let overflow = entries.len().saturating_sub(max_inbox_messages);
    if overflow > 0 {
        entries.drain(0..overflow);
    }
}

pub trait NetworkProtocolUnavailableError {
    fn network_protocol_unavailable(protocol: String) -> Self;
}

impl NetworkProtocolUnavailableError for crate::world_error::WorldError {
    fn network_protocol_unavailable(protocol: String) -> Self {
        Self::NetworkProtocolUnavailable { protocol }
    }
}

type InMemoryHandler<E> = Arc<dyn Fn(&[u8]) -> Result<Vec<u8>, E> + Send + Sync>;

pub struct InMemoryNetwork<E = crate::world_error::WorldError> {
    inbox: SubscriptionInbox,
    published: Arc<Mutex<Vec<NetworkMessage>>>,
    handlers: Arc<Mutex<HashMap<String, InMemoryHandler<E>>>>,
}

impl<E> Clone for InMemoryNetwork<E> {
    fn clone(&self) -> Self {
        Self {
            inbox: Arc::clone(&self.inbox),
            published: Arc::clone(&self.published),
            handlers: Arc::clone(&self.handlers),
        }
    }
}

impl<E> Default for InMemoryNetwork<E> {
    fn default() -> Self {
        Self {
            inbox: Arc::default(),
            published: Arc::default(),
            handlers: Arc::default(),
        }
    }
}

impl<E> InMemoryNetwork<E> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn published(&self) -> Vec<NetworkMessage> {
        self.published.lock().expect("lock published").clone()
    }
}

impl<E: NetworkProtocolUnavailableError + 'static> DistributedNetwork<E> for InMemoryNetwork<E> {
    fn publish(&self, topic: &str, payload: &[u8]) -> Result<(), E> {
        let message = NetworkMessage {
            topic: topic.to_string(),
            payload: payload.to_vec(),
        };
        {
            let mut published = self.published.lock().expect("lock published");
            published.push(message.clone());
        }
        push_bounded_inbox_message(
            &self.inbox,
            topic,
            message.payload,
            DEFAULT_SUBSCRIPTION_INBOX_MAX_MESSAGES,
        );
        Ok(())
    }

    fn subscribe(&self, topic: &str) -> Result<NetworkSubscription, E> {
        let mut inbox = self.inbox.lock().expect("lock inbox");
        inbox.entry(topic.to_string()).or_default();
        Ok(NetworkSubscription::new(
            topic.to_string(),
            Arc::clone(&self.inbox),
        ))
    }

    fn request(&self, protocol: &str, payload: &[u8]) -> Result<Vec<u8>, E> {
        let handler = {
            let handlers = self.handlers.lock().expect("lock handlers");
            handlers.get(protocol).cloned()
        };
        let handler =
            handler.ok_or_else(|| E::network_protocol_unavailable(protocol.to_string()))?;
        handler(payload)
    }

    fn register_handler(&self, protocol: &str, handler: NetworkHandler<E>) -> Result<(), E> {
        let mut handlers = self.handlers.lock().expect("lock handlers");
        handlers.insert(protocol.to_string(), Arc::from(handler));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::distributed_dht::PeerNodeRole;

    #[test]
    fn push_bounded_inbox_message_evicts_oldest_messages() {
        let inbox = Arc::new(Mutex::new(HashMap::<String, Vec<Vec<u8>>>::new()));
        push_bounded_inbox_message(&inbox, "topic-a", b"m1".to_vec(), 2);
        push_bounded_inbox_message(&inbox, "topic-a", b"m2".to_vec(), 2);
        push_bounded_inbox_message(&inbox, "topic-a", b"m3".to_vec(), 2);

        let mut guard = inbox.lock().expect("lock inbox");
        let queued = guard.remove("topic-a").expect("topic queue");
        assert_eq!(queued, vec![b"m2".to_vec(), b"m3".to_vec()]);
    }

    #[test]
    fn network_subscription_new_uses_default_bounded_limit() {
        let inbox = Arc::new(Mutex::new(HashMap::<String, Vec<Vec<u8>>>::new()));
        let subscription = NetworkSubscription::new("topic-a".to_string(), Arc::clone(&inbox));
        assert_eq!(
            subscription.max_inbox_messages(),
            DEFAULT_SUBSCRIPTION_INBOX_MAX_MESSAGES
        );
    }

    #[test]
    fn classify_network_bindings_maps_topics_and_protocols_to_lanes() {
        assert_eq!(
            classify_network_topic("aw.world.consensus.proposal"),
            Some(NetworkLane::ConsensusGossip)
        );
        assert_eq!(
            classify_network_topic("aw.world.replication"),
            Some(NetworkLane::Sync)
        );
        assert_eq!(
            classify_network_topic("aw.world.feedback.announce"),
            Some(NetworkLane::BlobState)
        );
        assert_eq!(
            classify_network_protocol("/aw/node/replication/fetch-commit/1.0.0"),
            Some(NetworkLane::Sync)
        );
        assert_eq!(
            classify_network_protocol("/aw/node/replication/fetch-blob/1.0.0"),
            Some(NetworkLane::BlobState)
        );
        assert_eq!(
            classify_network_protocol("/aw/rr/1.0.0/get_cached_peer_record"),
            Some(NetworkLane::Control)
        );
    }

    #[test]
    fn lane_role_policy_blocks_obvious_role_mismatches() {
        assert!(
            NetworkLane::ConsensusGossip
                .allows_role(PeerNodeRole::ValidatorCore, NetworkLaneOperation::Publish)
        );
        assert!(
            !NetworkLane::ConsensusGossip
                .allows_role(PeerNodeRole::ObserverLight, NetworkLaneOperation::Publish)
        );
        assert!(
            NetworkLane::Sync
                .allows_role(PeerNodeRole::ObserverLight, NetworkLaneOperation::Request)
        );
        assert!(
            !NetworkLane::Sync
                .allows_role(PeerNodeRole::ObserverLight, NetworkLaneOperation::Serve)
        );
        assert!(
            NetworkLane::BlobState
                .allows_role(PeerNodeRole::ObserverLight, NetworkLaneOperation::Request)
        );
        assert!(
            !NetworkLane::BlobState
                .allows_role(PeerNodeRole::ObserverLight, NetworkLaneOperation::Serve)
        );
        assert!(
            NetworkLane::BlobState
                .allows_role(PeerNodeRole::FullStorage, NetworkLaneOperation::Serve)
        );
        assert!(
            !NetworkLane::BlobState.allows_role(PeerNodeRole::Relay, NetworkLaneOperation::Serve)
        );
        assert!(NetworkLane::Control.allows_role(PeerNodeRole::Relay, NetworkLaneOperation::Serve));
    }

    #[test]
    fn fetch_blob_legacy_chunk_bound_fits_the_peer_window() {
        assert_eq!(FETCH_BLOB_MAX_RAW_CHUNK_BYTES, 2 * 1024 * 1024);
        assert!(
            fetch_blob_legacy_json_encoded_upper_bound(FETCH_BLOB_MAX_RAW_CHUNK_BYTES)
                <= FETCH_BLOB_RESPONSE_BYTES_PER_WINDOW
        );
        assert!(
            fetch_blob_legacy_json_encoded_upper_bound(
                FETCH_BLOB_MAX_RAW_CHUNK_BYTES.saturating_add(1)
            ) > FETCH_BLOB_RESPONSE_BYTES_PER_WINDOW
        );
        assert_eq!(
            FETCH_BLOB_GLOBAL_RESPONSE_BYTES_PER_WINDOW,
            FETCH_BLOB_RESPONSE_BYTES_PER_WINDOW * 8
        );
    }

    #[test]
    fn publish_evicts_oldest_messages_when_subscription_inbox_overflows() {
        let network = InMemoryNetwork::<crate::world_error::WorldError>::new();
        let subscription = network.subscribe("topic-a").expect("subscribe");
        let max = DEFAULT_SUBSCRIPTION_INBOX_MAX_MESSAGES;

        for index in 0..(max + 2) {
            let payload = format!("m{index}");
            network
                .publish("topic-a", payload.as_bytes())
                .expect("publish");
        }

        let drained = subscription.drain();
        assert_eq!(drained.len(), max);
        assert_eq!(drained.first().map(Vec::as_slice), Some(b"m2".as_slice()));
        let expected_last = format!("m{}", max + 1).into_bytes();
        assert_eq!(
            drained.last().map(Vec::as_slice),
            Some(expected_last.as_slice())
        );
    }
}
