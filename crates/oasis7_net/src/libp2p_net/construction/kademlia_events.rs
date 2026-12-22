use super::super::connection_lifecycle::refresh_peer_manager_views_after_record_error;
use super::super::kad_queries::handle_dht_progress_with_receiver_and_admission;
use super::super::peer_record_candidate::install_dht_discovered_peer_record;
use super::super::rendezvous_trigger::{
    RendezvousTriggerContext, context_for_dht_result, queue_cached_record_fallback,
};
use super::super::transport_paths::DialedTransportPath;
use super::*;

pub(super) struct KademliaEventContext<'a> {
    pub swarm: &'a mut libp2p::swarm::Swarm<Behaviour>,
    pub peer_manager_policy: &'a PeerManagerPolicy,
    pub peer_record_template: Option<&'a PeerRecord>,
    pub local_peer_id: PeerId,
    pub max_error_messages: usize,
    pub static_bootstrap_peer_ids: &'a HashSet<PeerId>,
    pub peers: &'a [PeerId],
    pub active_transport_paths: &'a HashMap<PeerId, TransportPath>,
    pub event_peer_record_receiver: &'a Arc<PeerRecordReceiver>,
    pub event_traffic_metrics: &'a SharedLibp2pTrafficMetrics,
    pub event_errors: &'a Arc<Mutex<Vec<String>>>,
    pub event_peer_healths: &'a Arc<Mutex<HashMap<String, PeerManagerPeerHealth>>>,
    pub event_peer_block_artifacts: &'a Arc<Mutex<HashMap<String, PeerManagerBlockArtifact>>>,
    pub event_reachability: &'a Arc<Mutex<Libp2pReachabilitySnapshot>>,
    pub pending_dht: &'a mut HashMap<kad::QueryId, PendingDhtQuery>,
    pub pending_peer_record_requests:
        &'a mut HashMap<request_response::OutboundRequestId, PendingPeerRecordRequest>,
    pub pending_discovery_peer_records: &'a mut HashSet<PeerId>,
    pub pending_connected_peer_records: &'a mut HashSet<PeerId>,
    pub pending_cached_peer_records: &'a mut HashSet<PeerId>,
    pub connected_peer_record_cooldowns: &'a mut HashMap<PeerId, i64>,
    pub cached_peer_record_cooldowns: &'a mut HashMap<PeerId, i64>,
    pub discovered_peer_records: &'a mut PeerRecordCache,
    pub discovery_observations: &'a mut peer_discovery_observations::DiscoveryObservations,
    pub known_transport_paths: &'a mut HashMap<PeerId, Vec<TransportPath>>,
    pub last_dialed_transport_paths: &'a mut HashMap<PeerId, DialedTransportPath>,
    pub failed_transport_path_labels: &'a mut HashSet<String>,
    pub peer_healths_by_id: &'a mut HashMap<PeerId, PeerManagerPeerHealth>,
    pub quarantined_active_peers: &'a mut HashSet<PeerId>,
    pub admitted_active_peers: &'a mut HashSet<PeerId>,
    pub pending_quarantine_disconnects: &'a mut HashSet<PeerId>,
    pub lifecycle_event_errors_at_ms: &'a mut HashMap<String, i64>,
    pub lifecycle_event_errors_last_prune_at_ms: &'a mut Option<i64>,
}

impl KademliaEventContext<'_> {
    fn queue_dht_fallback(&mut self, target: PeerId, triggers: Option<&RendezvousTriggerContext>) {
        queue_cached_record_fallback(
            self.swarm,
            self.pending_dht,
            self.pending_peer_record_requests,
            self.pending_cached_peer_records,
            self.cached_peer_record_cooldowns,
            self.event_traffic_metrics,
            self.peers,
            target,
            self.local_peer_id,
            triggers,
        );
    }
}

pub(super) fn handle_kademlia_event(event: kad::Event, mut ctx: KademliaEventContext<'_>) {
    match event {
        kad::Event::OutboundQueryProgressed {
            id, result, step, ..
        } => {
            let admission_budget = ctx.swarm.behaviour().peer_record_admission_budget();
            let action = if let Some(pending) = ctx.pending_dht.get_mut(&id) {
                handle_dht_progress_with_receiver_and_admission(
                    pending,
                    result,
                    step.last,
                    ctx.discovered_peer_records.clock(),
                    ctx.event_peer_record_receiver,
                    &admission_budget,
                )
            } else {
                DhtProgressAction::None
            };
            if step.last {
                ctx.swarm.behaviour_mut().discovery_budget.finish_dht(id);
                ctx.pending_dht.remove(&id);
            }
            match action {
                DhtProgressAction::None => {}
                DhtProgressAction::DiscoverPeers(found) => {
                    for peer_id in found {
                        maybe_queue_discovery_peer_record(
                            ctx.swarm,
                            ctx.pending_dht,
                            ctx.pending_discovery_peer_records,
                            ctx.discovered_peer_records,
                            peer_id,
                            ctx.local_peer_id,
                            peer_record_world_id(ctx.peer_record_template),
                        );
                        maybe_request_cached_peer_record(
                            ctx.swarm,
                            ctx.pending_peer_record_requests,
                            ctx.pending_cached_peer_records,
                            ctx.cached_peer_record_cooldowns,
                            ctx.event_traffic_metrics,
                            ctx.peers,
                            peer_id,
                            ctx.local_peer_id,
                        );
                    }
                }
                DhtProgressAction::DiscoveryError(err) => {
                    push_bounded_clone(
                        ctx.event_errors,
                        format!("libp2p discovery query failed: {err:?}"),
                        ctx.max_error_messages,
                        "lock errors",
                    );
                }
                DhtProgressAction::DiscoverPeerRecord {
                    peer_id,
                    upstream,
                    result,
                    rendezvous_triggers,
                } => {
                    ctx.pending_discovery_peer_records.remove(&peer_id);
                    let rendezvous_triggers = context_for_dht_result(
                        rendezvous_triggers,
                        upstream,
                        matches!(result.as_ref(), Ok(None)),
                    );
                    match *result {
                        Ok(Some(admitted)) => {
                            if !peer_record_matches_target(admitted.record(), peer_id) {
                                if let Some(triggers) = &rendezvous_triggers {
                                    triggers.clear();
                                }
                                push_bounded_clone(
                                    ctx.event_errors,
                                    format!(
                                        "libp2p discovered peer record target mismatch requested={peer_id} actual={}",
                                        admitted.record().record.peer_id
                                    ),
                                    ctx.max_error_messages,
                                    "lock errors",
                                );
                                ctx.queue_dht_fallback(peer_id, None);
                            } else if let Err(err) = install_dht_discovered_peer_record(
                                ctx.swarm,
                                ctx.discovered_peer_records,
                                ctx.discovery_observations,
                                ctx.known_transport_paths,
                                ctx.last_dialed_transport_paths,
                                ctx.active_transport_paths,
                                ctx.failed_transport_path_labels,
                                ctx.peer_record_template,
                                ctx.peer_manager_policy,
                                ctx.static_bootstrap_peer_ids,
                                admitted,
                                upstream,
                                rendezvous_triggers.as_ref(),
                                ctx.event_errors,
                                ctx.max_error_messages,
                            ) {
                                if let Some(refreshed) =
                                    refresh_peer_manager_views_after_record_error(
                                        &err,
                                        ctx.swarm,
                                        ctx.discovered_peer_records,
                                        ctx.discovery_observations,
                                        ctx.active_transport_paths,
                                        ctx.admitted_active_peers,
                                        ctx.peer_manager_policy,
                                        ctx.event_peer_healths,
                                        ctx.event_peer_block_artifacts,
                                        ctx.pending_quarantine_disconnects,
                                        ctx.event_errors,
                                        ctx.max_error_messages,
                                        ctx.event_reachability,
                                    )
                                {
                                    (
                                        *ctx.peer_healths_by_id,
                                        *ctx.quarantined_active_peers,
                                        *ctx.admitted_active_peers,
                                    ) = refreshed;
                                }
                                let err = err.into_world_error();
                                push_bounded_clone(
                                    ctx.event_errors,
                                    format!(
                                        "libp2p discovered peer record rejected peer={peer_id}: {err:?}"
                                    ),
                                    ctx.max_error_messages,
                                    "lock errors",
                                );
                                ctx.queue_dht_fallback(peer_id, None);
                            } else {
                                (
                                    *ctx.peer_healths_by_id,
                                    *ctx.quarantined_active_peers,
                                    *ctx.admitted_active_peers,
                                ) = refresh_peer_manager_views(
                                    ctx.swarm,
                                    ctx.discovered_peer_records,
                                    ctx.discovery_observations,
                                    ctx.active_transport_paths,
                                    ctx.admitted_active_peers,
                                    ctx.peer_manager_policy,
                                    ctx.event_peer_healths,
                                    ctx.event_peer_block_artifacts,
                                    ctx.pending_quarantine_disconnects,
                                    ctx.event_errors,
                                    ctx.max_error_messages,
                                    ctx.event_reachability,
                                );
                            }
                        }
                        Ok(None) => {
                            ctx.queue_dht_fallback(peer_id, rendezvous_triggers.as_ref());
                        }
                        Err(err) => {
                            if let Some(triggers) = &rendezvous_triggers {
                                triggers.clear();
                            }
                            push_bounded_clone(
                                ctx.event_errors,
                                format!(
                                    "libp2p discovered peer record load failed peer={peer_id}: {err:?}"
                                ),
                                ctx.max_error_messages,
                                "lock errors",
                            );
                            ctx.queue_dht_fallback(peer_id, None);
                        }
                    }
                }
            }
        }
        kad::Event::RoutingUpdated {
            peer, addresses, ..
        } => {
            handle_routing_updated(
                ctx.swarm,
                ctx.pending_dht,
                ctx.pending_discovery_peer_records,
                ctx.discovered_peer_records,
                peer,
                format!("{addresses:?}"),
                ctx.local_peer_id,
                ctx.peer_record_template,
                ctx.peers,
                ctx.pending_peer_record_requests,
                ctx.pending_connected_peer_records,
                ctx.connected_peer_record_cooldowns,
                ctx.event_traffic_metrics,
                ctx.event_errors,
                ctx.lifecycle_event_errors_at_ms,
                ctx.lifecycle_event_errors_last_prune_at_ms,
                ctx.max_error_messages,
                now_ms(),
                LIFECYCLE_EVENT_ERROR_COOLDOWN_MS,
            );
        }
        _ => {}
    }
}
