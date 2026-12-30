use super::discovery_budget::{MAX_COOLDOWN_ENTRIES, MAX_DISCOVERY_LIST_BYTES, MAX_PROXY_ATTEMPTS};
use super::durable_peer_record_publisher::LocalPeerRecordPublisher;
use super::peer_record_cache::PeerRecordCache;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use libp2p::identity::Keypair;
use libp2p::kad::{self, RecordKey};
use libp2p::request_response;
use libp2p::swarm::Swarm;
use libp2p::{Multiaddr, PeerId};

use crate::error::WorldError;
use crate::util::to_canonical_cbor;
use oasis7_proto::distributed::{dht_peer_discovery_key, dht_peer_record_key};
use oasis7_proto::distributed_dht::{PeerRecord, SignedPeerRecord};
use oasis7_proto::distributed_net::NetworkRequest;

use super::kad_queries::PendingDhtQuery;
use super::peer_discovery_observations::{DiscoveryIngress, DiscoveryObservations};
use super::peer_manager::PeerManagerPolicy;
use super::peer_record::put_record_query;
use super::peer_record_admission::{
    PeerRecordAdmissionPermit, PeerRecordAdmissionWorkUnit, admit_discovery_list_response,
    admit_optional_peer_record_response,
};
use super::peer_record_candidate::install_admitted_peer_record_with_rendezvous_triggers;
use super::peer_record_republish::handle_peer_record_exchange_request;
pub(super) use super::peer_record_republish::{
    RR_GET_CACHED_DISCOVERY_PEERS, RR_GET_CACHED_PEER_RECORD, RR_GET_LOCAL_PEER_RECORD,
};
use super::reachability::Libp2pReachabilitySnapshot;
pub(super) use super::rendezvous_operations::{
    maybe_discover_rendezvous_namespace, maybe_register_rendezvous_namespace,
    peer_record_enables_rendezvous,
};
use super::rendezvous_trigger::RendezvousTriggerContext;
use super::swarm_behaviour::Behaviour;
use super::traffic_metrics::{SharedLibp2pTrafficMetrics, record_request_outbound};
use super::transport_paths::TransportPath;
use super::utils::push_bounded_string_with_keyed_cooldown;
use super::{HandlerRegistration, push_bounded_clone};

#[path = "discovery_responses.rs"]
mod responses;
pub(super) use self::responses::{
    decode_cached_discovery_peers_response, handle_peer_record_outbound_failure,
    handle_peer_record_response,
};

#[cfg(test)]
pub(super) use super::peer_record_admission::decode_optional_peer_record_response;

pub(super) enum PendingPeerRecordRequest {
    ConnectedPeerRecord {
        peer_id: PeerId,
        target_owned_route_expected: bool,
    },
    CachedPeerRecord {
        ask_peer: PeerId,
        peer_id: PeerId,
        tried_proxies: Vec<PeerId>,
        rendezvous_triggers: Option<RendezvousTriggerContext>,
    },
    CachedDiscoveryPeers {
        peer_id: PeerId,
    },
}

impl PendingPeerRecordRequest {
    pub(super) fn protocol_label(&self) -> &'static str {
        match self {
            Self::ConnectedPeerRecord { .. } => RR_GET_LOCAL_PEER_RECORD,
            Self::CachedPeerRecord { .. } => RR_GET_CACHED_PEER_RECORD,
            Self::CachedDiscoveryPeers { .. } => RR_GET_CACHED_DISCOVERY_PEERS,
        }
    }
}

const PEER_RECORD_REQUEST_COOLDOWN_MS: i64 = 60_000;

pub(super) fn peer_record_world_id(template: Option<&PeerRecord>) -> &str {
    template
        .map(|record| record.world_id.as_str())
        .unwrap_or_default()
}

#[expect(
    clippy::too_many_arguments,
    reason = "Discovery state is kept explicit to preserve peer-record and routing event ordering"
)]
pub(super) fn log_routing_updated(
    event_errors: &Arc<Mutex<Vec<String>>>,
    lifecycle_event_errors_at_ms: &mut HashMap<String, i64>,
    lifecycle_event_errors_last_prune_at_ms: &mut Option<i64>,
    max_error_messages: usize,
    now_ms: i64,
    cooldown_ms: i64,
    peer: PeerId,
    addresses_debug: String,
) {
    push_bounded_string_with_keyed_cooldown(
        event_errors,
        lifecycle_event_errors_at_ms,
        lifecycle_event_errors_last_prune_at_ms,
        format!("routing-updated:{peer}"),
        format!("libp2p routing updated peer={peer} addrs={addresses_debug}"),
        max_error_messages,
        "lock errors",
        now_ms,
        cooldown_ms,
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) fn handle_routing_updated(
    swarm: &mut Swarm<Behaviour>,
    pending_dht: &mut HashMap<kad::QueryId, PendingDhtQuery>,
    pending_discovery_peer_records: &mut HashSet<PeerId>,
    discovered_peer_records: &PeerRecordCache,
    peer: PeerId,
    addresses_debug: String,
    local_peer_id: PeerId,
    peer_record_template: Option<&PeerRecord>,
    peers: &[PeerId],
    pending_peer_record_requests: &mut HashMap<
        request_response::OutboundRequestId,
        PendingPeerRecordRequest,
    >,
    pending_connected_peer_records: &mut HashSet<PeerId>,
    connected_peer_record_cooldowns: &mut HashMap<PeerId, i64>,
    event_traffic_metrics: &SharedLibp2pTrafficMetrics,
    event_errors: &Arc<Mutex<Vec<String>>>,
    lifecycle_event_errors_at_ms: &mut HashMap<String, i64>,
    lifecycle_event_errors_last_prune_at_ms: &mut Option<i64>,
    max_error_messages: usize,
    now_ms: i64,
    cooldown_ms: i64,
) {
    log_routing_updated(
        event_errors,
        lifecycle_event_errors_at_ms,
        lifecycle_event_errors_last_prune_at_ms,
        max_error_messages,
        now_ms,
        cooldown_ms,
        peer,
        addresses_debug,
    );
    maybe_queue_discovery_peer_record(
        swarm,
        pending_dht,
        pending_discovery_peer_records,
        discovered_peer_records,
        peer,
        local_peer_id,
        peer_record_world_id(peer_record_template),
    );
    if peers.contains(&peer) || swarm.is_connected(&peer) {
        maybe_request_connected_peer_record(
            swarm,
            pending_peer_record_requests,
            pending_connected_peer_records,
            connected_peer_record_cooldowns,
            event_traffic_metrics,
            peer,
            local_peer_id,
            peer_record_template.is_some(),
        );
    }
}

fn peer_record_request_in_cooldown(
    cooldowns: &mut HashMap<PeerId, i64>,
    peer_id: PeerId,
    now_ms: i64,
) -> bool {
    cooldowns.retain(|_, retry_at| *retry_at > now_ms);
    if !cooldowns.contains_key(&peer_id) && cooldowns.len() >= MAX_COOLDOWN_ENTRIES {
        return true;
    }
    match cooldowns.get(&peer_id).copied() {
        Some(retry_at_ms) if retry_at_ms > now_ms => true,
        Some(_) => {
            cooldowns.remove(&peer_id);
            false
        }
        None => false,
    }
}

fn note_peer_record_request_cooldown(
    cooldowns: &mut HashMap<PeerId, i64>,
    peer_id: PeerId,
    now_ms: i64,
) {
    cooldowns.insert(
        peer_id,
        now_ms.saturating_add(PEER_RECORD_REQUEST_COOLDOWN_MS),
    );
}

pub(super) fn start_peer_discovery_query(
    swarm: &mut Swarm<Behaviour>,
    pending_dht: &mut HashMap<kad::QueryId, PendingDhtQuery>,
    template: &PeerRecord,
    last_started_at_ms: &mut Option<i64>,
    now_ms: i64,
    cooldown_ms: i64,
) -> bool {
    if pending_dht
        .values()
        .any(|query| matches!(query, PendingDhtQuery::DiscoverPeers { .. }))
    {
        return false;
    }
    if last_started_at_ms
        .map(|last_ms| cooldown_ms > 0 && !super::should_republish(last_ms, now_ms, cooldown_ms))
        .unwrap_or(false)
    {
        return false;
    }
    if !swarm.behaviour_mut().discovery_budget.admit() {
        return false;
    }
    let key = dht_peer_discovery_key(template.world_id.as_str());
    let query_id = swarm
        .behaviour_mut()
        .kademlia
        .get_providers(RecordKey::new(&key));
    swarm.behaviour_mut().discovery_budget.track_dht(query_id);
    pending_dht.insert(
        query_id,
        PendingDhtQuery::DiscoverPeers {
            peers: HashSet::new(),
            error: None,
        },
    );
    *last_started_at_ms = Some(now_ms);
    true
}

pub(super) fn publish_discovery_provider(
    swarm: &mut Swarm<Behaviour>,
    provider_keys: &mut HashMap<String, i64>,
    world_id: &str,
) {
    let key = dht_peer_discovery_key(world_id);
    if swarm
        .behaviour_mut()
        .kademlia
        .start_providing(RecordKey::new(&key))
        .is_ok()
    {
        provider_keys.insert(key, super::now_ms());
    }
}

pub(super) fn maybe_queue_discovery_peer_record(
    swarm: &mut Swarm<Behaviour>,
    pending_dht: &mut HashMap<kad::QueryId, PendingDhtQuery>,
    pending_discovery_peer_records: &mut HashSet<PeerId>,
    discovered_peer_records: &PeerRecordCache,
    peer_id: PeerId,
    local_peer_id: PeerId,
    world_id: &str,
) {
    if world_id.trim().is_empty()
        || peer_id == local_peer_id
        || pending_discovery_peer_records.contains(&peer_id)
        || discovered_peer_records.contains_key(&peer_id)
    {
        return;
    }
    queue_refresh_peer_record(
        swarm,
        pending_dht,
        pending_discovery_peer_records,
        peer_id,
        local_peer_id,
        world_id,
    );
}

/// Refresh alone bypasses the presence dedupe; identity, pending and global budget remain.
pub(super) fn queue_refresh_peer_record(
    swarm: &mut Swarm<Behaviour>,
    pending_dht: &mut HashMap<kad::QueryId, PendingDhtQuery>,
    pending_discovery_peer_records: &mut HashSet<PeerId>,
    peer_id: PeerId,
    local_peer_id: PeerId,
    world_id: &str,
) {
    if world_id.trim().is_empty()
        || peer_id == local_peer_id
        || pending_discovery_peer_records.contains(&peer_id)
    {
        return;
    }
    if !swarm.behaviour_mut().discovery_budget.admit() {
        return;
    }
    let key = dht_peer_record_key(world_id, peer_id.to_string().as_str());
    let query_id = swarm
        .behaviour_mut()
        .kademlia
        .get_record(RecordKey::new(&key));
    pending_discovery_peer_records.insert(peer_id);
    swarm.behaviour_mut().discovery_budget.track_dht(query_id);
    pending_dht.insert(
        query_id,
        PendingDhtQuery::DiscoverPeerRecord {
            peer_id,
            upstream: None,
            record: None,
            error: None,
            rendezvous_triggers: None,
        },
    );
}

#[expect(
    clippy::too_many_arguments,
    reason = "Discovery state is kept explicit to preserve peer-record and routing event ordering"
)]
pub(super) fn maybe_request_connected_peer_record(
    swarm: &mut Swarm<Behaviour>,
    pending_peer_record_requests: &mut HashMap<
        request_response::OutboundRequestId,
        PendingPeerRecordRequest,
    >,
    pending_connected_peer_records: &mut HashSet<PeerId>,
    connected_peer_record_cooldowns: &mut HashMap<PeerId, i64>,
    traffic_metrics: &SharedLibp2pTrafficMetrics,
    peer_id: PeerId,
    local_peer_id: PeerId,
    target_owned_route_expected: bool,
) -> bool {
    let now_ms = super::now_ms();
    if peer_id == local_peer_id
        || pending_connected_peer_records.contains(&peer_id)
        || peer_record_request_in_cooldown(connected_peer_record_cooldowns, peer_id, now_ms)
    {
        return false;
    }
    if !super::swarm_behaviour::may_reuse_discovery_connection(swarm, peer_id)
        || !swarm.behaviour_mut().discovery_budget.admit()
    {
        return false;
    }
    record_request_outbound(traffic_metrics, RR_GET_LOCAL_PEER_RECORD, 0);
    let request_id = swarm.behaviour_mut().send_rr_request(
        &peer_id,
        NetworkRequest {
            protocol: RR_GET_LOCAL_PEER_RECORD.to_string(),
            payload: Vec::new(),
        },
        None,
    );
    pending_connected_peer_records.insert(peer_id);
    note_peer_record_request_cooldown(connected_peer_record_cooldowns, peer_id, now_ms);
    swarm
        .behaviour_mut()
        .discovery_budget
        .track_request(request_id);
    pending_peer_record_requests.insert(
        request_id,
        PendingPeerRecordRequest::ConnectedPeerRecord {
            peer_id,
            target_owned_route_expected,
        },
    );
    true
}

#[expect(
    clippy::too_many_arguments,
    reason = "Discovery state is kept explicit to preserve peer-record and routing event ordering"
)]
fn request_cached_peer_record_via(
    swarm: &mut Swarm<Behaviour>,
    pending_peer_record_requests: &mut HashMap<
        request_response::OutboundRequestId,
        PendingPeerRecordRequest,
    >,
    pending_cached_peer_records: &mut HashSet<PeerId>,
    cached_peer_record_cooldowns: &mut HashMap<PeerId, i64>,
    traffic_metrics: &SharedLibp2pTrafficMetrics,
    ask_peer: PeerId,
    peer_id: PeerId,
    local_peer_id: PeerId,
    tried_proxies: Vec<PeerId>,
) -> bool {
    request_cached_peer_record_via_with_triggers(
        swarm,
        pending_peer_record_requests,
        pending_cached_peer_records,
        cached_peer_record_cooldowns,
        traffic_metrics,
        ask_peer,
        peer_id,
        local_peer_id,
        tried_proxies,
        None,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "Proxy retry state and its exact rendezvous trigger context travel together"
)]
fn request_cached_peer_record_via_with_triggers(
    swarm: &mut Swarm<Behaviour>,
    pending_peer_record_requests: &mut HashMap<
        request_response::OutboundRequestId,
        PendingPeerRecordRequest,
    >,
    pending_cached_peer_records: &mut HashSet<PeerId>,
    cached_peer_record_cooldowns: &mut HashMap<PeerId, i64>,
    traffic_metrics: &SharedLibp2pTrafficMetrics,
    ask_peer: PeerId,
    peer_id: PeerId,
    local_peer_id: PeerId,
    mut tried_proxies: Vec<PeerId>,
    rendezvous_triggers: Option<RendezvousTriggerContext>,
) -> bool {
    if peer_id == local_peer_id
        || ask_peer == local_peer_id
        || pending_cached_peer_records.contains(&peer_id)
    {
        return false;
    }
    let now_ms = super::now_ms();
    cached_peer_record_cooldowns.retain(|_, until| *until > now_ms);
    if (tried_proxies.is_empty()
        && peer_record_request_in_cooldown(cached_peer_record_cooldowns, peer_id, now_ms))
        || tried_proxies.len() >= MAX_PROXY_ATTEMPTS
        || tried_proxies.contains(&ask_peer)
        || (!cached_peer_record_cooldowns.contains_key(&peer_id)
            && cached_peer_record_cooldowns.len() >= MAX_COOLDOWN_ENTRIES)
        || !super::swarm_behaviour::may_reuse_discovery_connection(swarm, ask_peer)
        || !swarm.behaviour_mut().discovery_budget.admit()
    {
        return false;
    }
    if !tried_proxies.contains(&ask_peer) {
        tried_proxies.push(ask_peer);
    }
    record_request_outbound(
        traffic_metrics,
        RR_GET_CACHED_PEER_RECORD,
        peer_id.to_string().len(),
    );
    let request_id = swarm.behaviour_mut().send_rr_request(
        &ask_peer,
        NetworkRequest {
            protocol: RR_GET_CACHED_PEER_RECORD.to_string(),
            payload: peer_id.to_string().into_bytes(),
        },
        None,
    );
    pending_cached_peer_records.insert(peer_id);
    note_peer_record_request_cooldown(cached_peer_record_cooldowns, peer_id, super::now_ms());
    swarm
        .behaviour_mut()
        .discovery_budget
        .track_request(request_id);
    pending_peer_record_requests.insert(
        request_id,
        PendingPeerRecordRequest::CachedPeerRecord {
            ask_peer,
            peer_id,
            tried_proxies,
            rendezvous_triggers,
        },
    );
    true
}

fn select_cached_peer_record_proxy(
    connected_peers: &[PeerId],
    peer_id: PeerId,
    local_peer_id: PeerId,
    excluded_peers: &[PeerId],
) -> Option<PeerId> {
    connected_peers.iter().copied().find(|candidate| {
        *candidate != peer_id && *candidate != local_peer_id && !excluded_peers.contains(candidate)
    })
}

#[expect(
    clippy::too_many_arguments,
    reason = "Discovery state is kept explicit to preserve peer-record and routing event ordering"
)]
pub(super) fn maybe_request_cached_peer_record(
    swarm: &mut Swarm<Behaviour>,
    pending_peer_record_requests: &mut HashMap<
        request_response::OutboundRequestId,
        PendingPeerRecordRequest,
    >,
    pending_cached_peer_records: &mut HashSet<PeerId>,
    cached_peer_record_cooldowns: &mut HashMap<PeerId, i64>,
    traffic_metrics: &SharedLibp2pTrafficMetrics,
    connected_peers: &[PeerId],
    peer_id: PeerId,
    local_peer_id: PeerId,
) -> bool {
    let now_ms = super::now_ms();
    if peer_id == local_peer_id
        || pending_cached_peer_records.contains(&peer_id)
        || peer_record_request_in_cooldown(cached_peer_record_cooldowns, peer_id, now_ms)
    {
        return false;
    }
    let Some(ask_peer) =
        select_cached_peer_record_proxy(connected_peers, peer_id, local_peer_id, &[])
    else {
        return false;
    };
    request_cached_peer_record_via(
        swarm,
        pending_peer_record_requests,
        pending_cached_peer_records,
        cached_peer_record_cooldowns,
        traffic_metrics,
        ask_peer,
        peer_id,
        local_peer_id,
        Vec::new(),
    )
}

pub(super) fn maybe_request_cached_discovery_peers(
    swarm: &mut Swarm<Behaviour>,
    pending_peer_record_requests: &mut HashMap<
        request_response::OutboundRequestId,
        PendingPeerRecordRequest,
    >,
    pending_cached_discovery_peers: &mut HashSet<PeerId>,
    cached_discovery_peer_cooldowns: &mut HashMap<PeerId, i64>,
    traffic_metrics: &SharedLibp2pTrafficMetrics,
    peer_id: PeerId,
    local_peer_id: PeerId,
) -> bool {
    let now_ms = super::now_ms();
    if peer_id == local_peer_id
        || pending_cached_discovery_peers.contains(&peer_id)
        || peer_record_request_in_cooldown(cached_discovery_peer_cooldowns, peer_id, now_ms)
    {
        return false;
    }
    if !super::swarm_behaviour::may_reuse_discovery_connection(swarm, peer_id)
        || !swarm.behaviour_mut().discovery_budget.admit()
    {
        return false;
    }
    record_request_outbound(traffic_metrics, RR_GET_CACHED_DISCOVERY_PEERS, 0);
    let request_id = swarm.behaviour_mut().send_rr_request(
        &peer_id,
        NetworkRequest {
            protocol: RR_GET_CACHED_DISCOVERY_PEERS.to_string(),
            payload: Vec::new(),
        },
        None,
    );
    pending_cached_discovery_peers.insert(peer_id);
    note_peer_record_request_cooldown(cached_discovery_peer_cooldowns, peer_id, now_ms);
    swarm
        .behaviour_mut()
        .discovery_budget
        .track_request(request_id);
    pending_peer_record_requests.insert(
        request_id,
        PendingPeerRecordRequest::CachedDiscoveryPeers { peer_id },
    );
    true
}

#[expect(
    clippy::too_many_arguments,
    reason = "Discovery state is kept explicit to preserve peer-record and routing event ordering"
)]
#[cfg(test)]
pub(super) fn process_discovered_peer_record(
    swarm: &mut Swarm<Behaviour>,
    discovered_peer_records: &mut PeerRecordCache,
    discovery_observations: &mut DiscoveryObservations,
    known_transport_paths: &mut HashMap<PeerId, Vec<TransportPath>>,
    last_dialed_transport_paths: &mut HashMap<PeerId, super::transport_paths::DialedTransportPath>,
    active_transport_paths: &HashMap<PeerId, TransportPath>,
    failed_transport_path_labels: &mut HashSet<String>,
    template: Option<&PeerRecord>,
    peer_manager_policy: &PeerManagerPolicy,
    static_bootstrap_peer_ids: &HashSet<PeerId>,
    record: SignedPeerRecord,
    ingress: DiscoveryIngress,
) -> Result<(), WorldError> {
    super::peer_record_candidate::process_signed_peer_record(
        swarm,
        discovered_peer_records,
        discovery_observations,
        known_transport_paths,
        last_dialed_transport_paths,
        active_transport_paths,
        failed_transport_path_labels,
        template,
        peer_manager_policy,
        static_bootstrap_peer_ids,
        record,
        ingress,
    )
    .map_err(super::peer_record_candidate::PeerRecordInstallError::into_world_error)
}

pub(super) fn peer_record_matches_target(
    record: &SignedPeerRecord,
    requested_peer_id: PeerId,
) -> bool {
    record
        .record
        .peer_id
        .parse::<PeerId>()
        .map(|record_peer_id| record_peer_id == requested_peer_id)
        .unwrap_or(false)
}

#[expect(
    clippy::too_many_arguments,
    reason = "Discovery state is kept explicit to preserve peer-record and routing event ordering"
)]
#[cfg(test)]
pub(super) fn handle_request_response_request(
    request: &NetworkRequest,
    handlers: &HashMap<String, HandlerRegistration>,
    peer_record_template: Option<&PeerRecord>,
    keypair: &Keypair,
    listening_addrs: &Arc<Mutex<Vec<Multiaddr>>>,
    reachability: &Arc<Mutex<Libp2pReachabilitySnapshot>>,
    allow_loopback_external_addrs_for_testing: bool,
    discovered_peer_records: &PeerRecordCache,
) -> Result<Vec<u8>, WorldError> {
    let local_publisher = Arc::new(Mutex::new(LocalPeerRecordPublisher::Legacy));
    handle_request_response_request_with_publisher(
        request,
        handlers,
        peer_record_template,
        keypair,
        listening_addrs,
        reachability,
        allow_loopback_external_addrs_for_testing,
        discovered_peer_records,
        &local_publisher,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "Discovery state is kept explicit to preserve peer-record and routing event ordering"
)]
pub(super) fn handle_request_response_request_with_publisher(
    request: &NetworkRequest,
    handlers: &HashMap<String, HandlerRegistration>,
    peer_record_template: Option<&PeerRecord>,
    keypair: &Keypair,
    listening_addrs: &Arc<Mutex<Vec<Multiaddr>>>,
    reachability: &Arc<Mutex<Libp2pReachabilitySnapshot>>,
    allow_loopback_external_addrs_for_testing: bool,
    discovered_peer_records: &PeerRecordCache,
    local_publisher: &Arc<Mutex<LocalPeerRecordPublisher>>,
) -> Result<Vec<u8>, WorldError> {
    if let Some(response) = handle_peer_record_exchange_request(
        request,
        peer_record_template,
        keypair,
        listening_addrs,
        reachability,
        allow_loopback_external_addrs_for_testing,
        discovered_peer_records,
        local_publisher,
    )? {
        return Ok(response);
    }
    if let Some(handler) = handlers.get(&request.protocol) {
        if let Some(admission) = handler.admission.as_ref() {
            admission(&request.payload)?;
        }
        let context = oasis7_proto::distributed_net::NetworkRequestContext::new(
            std::time::Instant::now() + std::time::Duration::from_secs(30),
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
        );
        (handler.handler)(&context, &request.payload)
    } else {
        Err(WorldError::NetworkProtocolUnavailable {
            protocol: request.protocol.clone(),
        })
    }
}

#[cfg(test)]
#[path = "discovery_budget_tests.rs"]
mod budget_tests;
