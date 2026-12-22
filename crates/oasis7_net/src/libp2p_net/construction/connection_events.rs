use std::io;

use libp2p::TransportError;
use libp2p::core::connection::ConnectedPoint;
use libp2p::swarm::{ConnectionId, DialError, ListenError, Swarm};

use super::super::rendezvous_operations::forget_rendezvous_registration;
use super::super::resource_budget::{
    dial_hit_handshake_deadline, has_handshake_deadline_error, listener_hit_handshake_deadline,
};
use super::super::transport_paths::{self, DialedTransportPath};
use super::*;

pub(super) struct ConnectionEstablishedParams {
    pub peer_id: PeerId,
    pub connection_id: ConnectionId,
    pub endpoint: ConnectedPoint,
    pub concurrent_dial_errors: Option<Vec<(Multiaddr, TransportError<io::Error>)>>,
}

pub(super) struct ConnectionEventContext<'a> {
    pub swarm: &'a mut Swarm<Behaviour>,
    pub peer_manager_policy: &'a PeerManagerPolicy,
    pub peer_record_template: Option<&'a PeerRecord>,
    pub local_peer_id: PeerId,
    pub max_error_messages: usize,
    pub discovery_query_cooldown_ms: i64,
    pub discovered_peer_records: &'a PeerRecordCache,
    pub discovery_observations: &'a peer_discovery_observations::DiscoveryObservations,
    pub known_transport_paths: &'a HashMap<PeerId, Vec<TransportPath>>,
    pub event_connected_peers: &'a Arc<Mutex<HashSet<PeerId>>>,
    pub event_traffic_metrics: &'a SharedLibp2pTrafficMetrics,
    pub event_errors: &'a Arc<Mutex<Vec<String>>>,
    pub event_peer_healths: &'a Arc<Mutex<HashMap<String, PeerManagerPeerHealth>>>,
    pub event_peer_block_artifacts: &'a Arc<Mutex<HashMap<String, PeerManagerBlockArtifact>>>,
    pub event_reachability: &'a Arc<Mutex<Libp2pReachabilitySnapshot>>,
    pub peers: &'a mut Vec<PeerId>,
    pub pending_dht: &'a mut HashMap<kad::QueryId, PendingDhtQuery>,
    pub pending_peer_record_requests:
        &'a mut HashMap<request_response::OutboundRequestId, PendingPeerRecordRequest>,
    pub pending_discovery_peer_records: &'a mut HashSet<PeerId>,
    pub pending_connected_peer_records: &'a mut HashSet<PeerId>,
    pub pending_cached_discovery_peers: &'a mut HashSet<PeerId>,
    pub connected_peer_record_cooldowns: &'a mut HashMap<PeerId, i64>,
    pub cached_peer_record_cooldowns: &'a mut HashMap<PeerId, i64>,
    pub cached_discovery_peer_cooldowns: &'a mut HashMap<PeerId, i64>,
    pub active_transport_paths: &'a mut HashMap<PeerId, TransportPath>,
    pub last_dialed_transport_paths: &'a mut HashMap<PeerId, DialedTransportPath>,
    pub failed_transport_path_labels: &'a mut HashSet<String>,
    pub established_transport_paths_by_connection: &'a mut HashMap<ConnectionId, TransportPath>,
    pub established_connections_by_peer: &'a mut HashMap<PeerId, HashSet<ConnectionId>>,
    pub peer_healths_by_id: &'a mut HashMap<PeerId, PeerManagerPeerHealth>,
    pub quarantined_active_peers: &'a mut HashSet<PeerId>,
    pub admitted_active_peers: &'a mut HashSet<PeerId>,
    pub pending_quarantine_disconnects: &'a mut HashSet<PeerId>,
    pub pending_rendezvous_registers: &'a mut HashSet<PeerId>,
    pub pending_rendezvous_discovers: &'a mut HashSet<PeerId>,
    pub registered_rendezvous_nodes: &'a mut HashSet<PeerId>,
    pub rendezvous_cookies: &'a mut HashMap<PeerId, rendezvous::Cookie>,
    pub peer_discovery_query_last_started_at_ms: &'a mut Option<i64>,
    pub lifecycle_event_errors_at_ms: &'a mut HashMap<String, i64>,
    pub lifecycle_event_errors_last_prune_at_ms: &'a mut Option<i64>,
}

impl ConnectionEventContext<'_> {
    fn refresh_views(&mut self) {
        (
            *self.peer_healths_by_id,
            *self.quarantined_active_peers,
            *self.admitted_active_peers,
        ) = refresh_peer_manager_views(
            self.swarm,
            self.discovered_peer_records,
            self.discovery_observations,
            self.active_transport_paths,
            self.admitted_active_peers,
            self.peer_manager_policy,
            self.event_peer_healths,
            self.event_peer_block_artifacts,
            self.pending_quarantine_disconnects,
            self.event_errors,
            self.max_error_messages,
            self.event_reachability,
        );
    }
}

pub(super) fn handle_connection_established(
    params: ConnectionEstablishedParams,
    mut ctx: ConnectionEventContext<'_>,
) {
    let ConnectionEstablishedParams {
        peer_id,
        connection_id,
        endpoint,
        concurrent_dial_errors,
    } = params;
    if concurrent_dial_errors
        .as_deref()
        .is_some_and(has_handshake_deadline_error)
    {
        ctx.swarm.behaviour().note_handshake_deadline();
    }
    if !ctx.peers.contains(&peer_id) {
        ctx.peers.push(peer_id);
    }
    ctx.event_connected_peers
        .lock()
        .expect("lock connected peers")
        .insert(peer_id);
    let (connection_direction, connection_addr) = match &endpoint {
        ConnectedPoint::Dialer { address, .. } => ("outbound", address),
        ConnectedPoint::Listener { send_back_addr, .. } => ("inbound", send_back_addr),
    };
    push_bounded_string_with_keyed_cooldown(
        ctx.event_errors,
        ctx.lifecycle_event_errors_at_ms,
        ctx.lifecycle_event_errors_last_prune_at_ms,
        format!("connection-established:{peer_id}"),
        format!(
            "libp2p connection established peer={peer_id} direction={connection_direction} addr={connection_addr}"
        ),
        ctx.max_error_messages,
        "lock errors",
        now_ms(),
        LIFECYCLE_EVENT_ERROR_COOLDOWN_MS,
    );
    let (refreshed_active_path, _dialed_addr) = record_established_connection(
        ctx.known_transport_paths,
        ctx.active_transport_paths,
        ctx.last_dialed_transport_paths,
        ctx.failed_transport_path_labels,
        ctx.established_transport_paths_by_connection,
        ctx.established_connections_by_peer,
        peer_id,
        connection_id,
        &endpoint,
    );
    log_active_transport_path(
        ctx.event_errors,
        ctx.lifecycle_event_errors_at_ms,
        ctx.lifecycle_event_errors_last_prune_at_ms,
        peer_id,
        refreshed_active_path.as_ref(),
        ctx.max_error_messages,
        now_ms(),
        LIFECYCLE_EVENT_ERROR_COOLDOWN_MS,
    );
    prune_redundant_peer_connections(
        ctx.swarm,
        ctx.established_transport_paths_by_connection,
        ctx.established_connections_by_peer,
        peer_id,
        ctx.event_errors,
        ctx.lifecycle_event_errors_at_ms,
        ctx.lifecycle_event_errors_last_prune_at_ms,
        ctx.max_error_messages,
        now_ms(),
        LIFECYCLE_EVENT_ERROR_COOLDOWN_MS,
    );
    maybe_queue_discovery_peer_record(
        ctx.swarm,
        ctx.pending_dht,
        ctx.pending_discovery_peer_records,
        ctx.discovered_peer_records,
        peer_id,
        ctx.local_peer_id,
        peer_record_world_id(ctx.peer_record_template),
    );
    maybe_request_connected_peer_record(
        ctx.swarm,
        ctx.pending_peer_record_requests,
        ctx.pending_connected_peer_records,
        ctx.connected_peer_record_cooldowns,
        ctx.event_traffic_metrics,
        peer_id,
        ctx.local_peer_id,
        ctx.peer_record_template.is_some(),
    );
    maybe_request_cached_discovery_peers(
        ctx.swarm,
        ctx.pending_peer_record_requests,
        ctx.pending_cached_discovery_peers,
        ctx.cached_discovery_peer_cooldowns,
        ctx.event_traffic_metrics,
        peer_id,
        ctx.local_peer_id,
    );
    if let Some(template) = ctx.peer_record_template {
        if let Err(err) = maybe_register_rendezvous_namespace(
            ctx.swarm,
            ctx.pending_rendezvous_registers,
            ctx.registered_rendezvous_nodes,
            peer_id,
            ctx.local_peer_id,
            template,
        ) {
            push_bounded_clone(
                ctx.event_errors,
                format!("libp2p rendezvous register failed peer={peer_id}: {err:?}"),
                ctx.max_error_messages,
                "lock errors",
            );
        }
        if let Err(err) = maybe_discover_rendezvous_namespace(
            ctx.swarm,
            ctx.pending_rendezvous_discovers,
            ctx.rendezvous_cookies,
            peer_id,
            ctx.local_peer_id,
            template,
        ) {
            push_bounded_clone(
                ctx.event_errors,
                format!("libp2p rendezvous discover failed peer={peer_id}: {err:?}"),
                ctx.max_error_messages,
                "lock errors",
            );
        }
        start_peer_discovery_query(
            ctx.swarm,
            ctx.pending_dht,
            template,
            ctx.peer_discovery_query_last_started_at_ms,
            now_ms(),
            ctx.discovery_query_cooldown_ms,
        );
    }
    ctx.refresh_views();
}

pub(super) fn handle_connection_closed(
    peer_id: PeerId,
    connection_id: ConnectionId,
    num_established: u32,
    mut ctx: ConnectionEventContext<'_>,
) {
    if num_established > 0 {
        let refreshed_active_path = refresh_active_path_after_connection_close(
            ctx.active_transport_paths,
            ctx.established_transport_paths_by_connection,
            ctx.established_connections_by_peer,
            peer_id,
            connection_id,
        );
        push_bounded_string_with_keyed_cooldown(
            ctx.event_errors,
            ctx.lifecycle_event_errors_at_ms,
            ctx.lifecycle_event_errors_last_prune_at_ms,
            format!("connection-closed-partial:{peer_id}"),
            format!(
                "libp2p connection closed peer={peer_id} num_established={num_established} active_path={}",
                refreshed_active_path
                    .as_ref()
                    .map(|path| path.addr.to_string())
                    .unwrap_or_else(|| "none".to_string())
            ),
            ctx.max_error_messages,
            "lock errors",
            now_ms(),
            LIFECYCLE_EVENT_ERROR_COOLDOWN_MS,
        );
    } else {
        let disconnected_path = ctx.active_transport_paths.get(&peer_id).cloned();
        ctx.established_transport_paths_by_connection
            .remove(&connection_id);
        ctx.established_connections_by_peer.remove(&peer_id);
        let quarantined = clear_disconnected_peer_state(
            ctx.peers,
            ctx.admitted_active_peers,
            ctx.quarantined_active_peers,
            ctx.pending_quarantine_disconnects,
            ctx.active_transport_paths,
            ctx.last_dialed_transport_paths,
            ctx.connected_peer_record_cooldowns,
            ctx.cached_peer_record_cooldowns,
            ctx.cached_discovery_peer_cooldowns,
            ctx.pending_rendezvous_registers,
            ctx.pending_rendezvous_discovers,
            ctx.registered_rendezvous_nodes,
            ctx.rendezvous_cookies,
            ctx.event_connected_peers,
            peer_id,
        );
        forget_rendezvous_registration(ctx.swarm, peer_id);
        if quarantined {
            push_bounded_clone(
                ctx.event_errors,
                format!("libp2p peer manager quarantine suppresses failover peer={peer_id}"),
                ctx.max_error_messages,
                "lock errors",
            );
        } else {
            failover_after_disconnect(
                ctx.swarm,
                ctx.known_transport_paths,
                ctx.active_transport_paths,
                ctx.last_dialed_transport_paths,
                ctx.failed_transport_path_labels,
                ctx.event_errors,
                ctx.max_error_messages,
                peer_id,
                disconnected_path,
            );
        }
        push_bounded_string_with_keyed_cooldown(
            ctx.event_errors,
            ctx.lifecycle_event_errors_at_ms,
            ctx.lifecycle_event_errors_last_prune_at_ms,
            format!("connection-closed-final:{peer_id}"),
            format!("libp2p connection closed peer={peer_id}"),
            ctx.max_error_messages,
            "lock errors",
            now_ms(),
            LIFECYCLE_EVENT_ERROR_COOLDOWN_MS,
        );
    }
    ctx.refresh_views();
}

pub(super) struct OutgoingErrorContext<'a> {
    pub swarm: &'a mut Swarm<Behaviour>,
    pub known_transport_paths: &'a HashMap<PeerId, Vec<TransportPath>>,
    pub last_dialed_transport_paths: &'a mut HashMap<PeerId, DialedTransportPath>,
    pub failed_transport_path_labels: &'a mut HashSet<String>,
    pub quarantined_active_peers: &'a HashSet<PeerId>,
    pub pending_quarantine_disconnects: &'a HashSet<PeerId>,
    pub event_errors: &'a Arc<Mutex<Vec<String>>>,
    pub max_error_messages: usize,
}

pub(super) fn handle_outgoing_connection_error(
    peer_id: Option<PeerId>,
    connection_id: ConnectionId,
    error: DialError,
    ctx: OutgoingErrorContext<'_>,
) {
    if dial_hit_handshake_deadline(&error) {
        ctx.swarm.behaviour().note_handshake_deadline();
    }
    if let Some(peer_id) = peer_id {
        if ctx.quarantined_active_peers.contains(&peer_id)
            || ctx.pending_quarantine_disconnects.contains(&peer_id)
        {
            ctx.last_dialed_transport_paths.remove(&peer_id);
            push_bounded_clone(
                ctx.event_errors,
                format!("libp2p peer manager quarantine suppresses retry peer={peer_id}"),
                ctx.max_error_messages,
                "lock errors",
            );
        } else if let Some(last_path) = transport_paths::take_retryable_transport_path(
            ctx.last_dialed_transport_paths,
            peer_id,
            connection_id,
            &error,
        ) {
            match retry_transport_path_after_error(
                ctx.swarm,
                ctx.known_transport_paths,
                ctx.last_dialed_transport_paths,
                ctx.failed_transport_path_labels,
                last_path,
            ) {
                Ok(Some((last_path, next_path))) => {
                    push_bounded_clone(
                        ctx.event_errors,
                        format!(
                            "libp2p transport retry peer={peer_id} from={} to={}",
                            last_path.addr, next_path.addr,
                        ),
                        ctx.max_error_messages,
                        "lock errors",
                    );
                }
                Err(retry_err) => {
                    push_bounded_clone(
                        ctx.event_errors,
                        format!("libp2p transport retry dial failed peer={peer_id}: {retry_err:?}"),
                        ctx.max_error_messages,
                        "lock errors",
                    );
                }
                Ok(None) => {}
            }
        }
    }
    runtime_support::log_connection_error(
        ctx.event_errors,
        ctx.max_error_messages,
        format!("libp2p outgoing connection error peer={peer_id:?}: {error:?}"),
    );
}

pub(super) fn handle_incoming_connection_error(
    swarm: &mut Swarm<Behaviour>,
    event_errors: &Arc<Mutex<Vec<String>>>,
    max_error_messages: usize,
    error: ListenError,
) {
    if listener_hit_handshake_deadline(&error) {
        swarm.behaviour().note_handshake_deadline();
    }
    runtime_support::log_connection_error(
        event_errors,
        max_error_messages,
        format!("libp2p incoming connection error: {error:?}"),
    );
}
