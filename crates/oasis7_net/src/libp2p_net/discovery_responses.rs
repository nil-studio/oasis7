use super::*;

#[expect(
    clippy::too_many_arguments,
    reason = "Discovery state is kept explicit to preserve peer-record and routing event ordering"
)]
pub(in super::super) fn handle_peer_record_response(
    swarm: &mut Swarm<Behaviour>,
    kind: PendingPeerRecordRequest,
    response_source: PeerId,
    payload: &[u8],
    pending_peer_record_requests: &mut HashMap<
        request_response::OutboundRequestId,
        PendingPeerRecordRequest,
    >,
    pending_dht: &mut HashMap<kad::QueryId, PendingDhtQuery>,
    discovered_peer_records: &mut PeerRecordCache,
    discovery_observations: &mut DiscoveryObservations,
    known_transport_paths: &mut HashMap<PeerId, Vec<TransportPath>>,
    last_dialed_transport_paths: &mut HashMap<
        PeerId,
        super::super::transport_paths::DialedTransportPath,
    >,
    active_transport_paths: &HashMap<PeerId, TransportPath>,
    connected_peers: &[PeerId],
    traffic_metrics: &SharedLibp2pTrafficMetrics,
    failed_transport_path_labels: &mut HashSet<String>,
    pending_discovery_peer_records: &mut HashSet<PeerId>,
    cached_peer_record_cooldowns: &mut HashMap<PeerId, i64>,
    peer_record_template: Option<&PeerRecord>,
    local_peer_id: PeerId,
    pending_connected_peer_records: &mut HashSet<PeerId>,
    pending_cached_peer_records: &mut HashSet<PeerId>,
    pending_cached_discovery_peers: &mut HashSet<PeerId>,
    max_error_messages: usize,
    event_errors: &Arc<Mutex<Vec<String>>>,
    peer_manager_policy: &PeerManagerPolicy,
    static_bootstrap_peer_ids: &HashSet<PeerId>,
) {
    clear_pending_peer_record_request(
        &kind,
        pending_connected_peer_records,
        pending_cached_peer_records,
        pending_cached_discovery_peers,
    );
    let requested_peer_id = match &kind {
        PendingPeerRecordRequest::ConnectedPeerRecord { peer_id, .. }
        | PendingPeerRecordRequest::CachedDiscoveryPeers { peer_id } => *peer_id,
        PendingPeerRecordRequest::CachedPeerRecord { peer_id, .. } => *peer_id,
    };
    let response_via_peer_id = match &kind {
        PendingPeerRecordRequest::ConnectedPeerRecord { .. } => None,
        PendingPeerRecordRequest::CachedPeerRecord { ask_peer, .. }
        | PendingPeerRecordRequest::CachedDiscoveryPeers { peer_id: ask_peer } => Some(*ask_peer),
    };
    let rendezvous_triggers = match &kind {
        PendingPeerRecordRequest::CachedPeerRecord {
            rendezvous_triggers,
            ..
        } => rendezvous_triggers.clone(),
        _ => None,
    };
    let admission_budget = swarm.behaviour().peer_record_admission_budget();
    if let PendingPeerRecordRequest::CachedDiscoveryPeers { peer_id } = &kind {
        let peer_ids = match admit_discovery_list_response(
            &admission_budget,
            response_source,
            *peer_id,
            payload,
        ) {
            Ok(peer_ids) => peer_ids,
            Err(err) => {
                push_bounded_clone(
                    event_errors,
                    format!("libp2p cached discovery response rejected peer={peer_id}: {err:?}"),
                    max_error_messages,
                    "lock errors",
                );
                return;
            }
        };
        for discovered_peer_id in peer_ids {
            maybe_queue_discovery_peer_record(
                swarm,
                pending_dht,
                pending_discovery_peer_records,
                discovered_peer_records,
                discovered_peer_id,
                local_peer_id,
                peer_record_world_id(peer_record_template),
            );
            let _ = request_cached_peer_record_via(
                swarm,
                pending_peer_record_requests,
                pending_cached_peer_records,
                cached_peer_record_cooldowns,
                traffic_metrics,
                *peer_id,
                discovered_peer_id,
                local_peer_id,
                Vec::new(),
            );
        }
        return;
    }
    let expected_source = response_via_peer_id.unwrap_or(requested_peer_id);
    if response_source != expected_source {
        if let Some(triggers) = &rendezvous_triggers {
            triggers.clear();
        }
        let _ = PeerRecordAdmissionPermit::admit_payload(
            &admission_budget,
            Some(response_source),
            PeerRecordAdmissionWorkUnit::PeerRecordResponse,
            payload,
            super::super::peer_record::MAX_SIGNED_PEER_RECORD_BYTES,
        );
        push_bounded_clone(
            event_errors,
            "libp2p peer-record response came from an unexpected peer".into(),
            max_error_messages,
            "lock errors",
        );
        return;
    }
    match admit_optional_peer_record_response(&admission_budget, response_source, payload) {
        Ok(Some(admitted)) => {
            let record = admitted.record().clone();
            let attempt_trigger_evidence =
                super::super::rendezvous_trigger::active_attempt_evidence(
                    &record,
                    Some(response_source),
                    rendezvous_triggers.as_ref(),
                );
            if !peer_record_matches_target(&record, requested_peer_id) {
                if let Some(triggers) = &rendezvous_triggers {
                    triggers.clear();
                }
                push_bounded_clone(
                    event_errors,
                    format!(
                        "libp2p peer record response target mismatch requested={requested_peer_id} actual={}",
                        record.record.peer_id
                    ),
                    max_error_messages,
                    "lock errors",
                );
            } else if let Err(err) = install_admitted_peer_record_with_rendezvous_triggers(
                swarm,
                discovered_peer_records,
                discovery_observations,
                known_transport_paths,
                last_dialed_transport_paths,
                active_transport_paths,
                failed_transport_path_labels,
                peer_record_template,
                peer_manager_policy,
                static_bootstrap_peer_ids,
                admitted,
                Some(response_source),
                PeerRecordAdmissionWorkUnit::PeerRecordResponse,
                match &kind {
                    PendingPeerRecordRequest::ConnectedPeerRecord { .. } => {
                        DiscoveryIngress::Direct {
                            peer: response_source,
                        }
                    }
                    PendingPeerRecordRequest::CachedPeerRecord { .. } => {
                        DiscoveryIngress::PeerExchange {
                            upstream: response_source,
                        }
                    }
                    PendingPeerRecordRequest::CachedDiscoveryPeers { .. } => {
                        unreachable!("ID-only response handled above")
                    }
                },
                rendezvous_triggers.as_ref(),
            ) {
                push_bounded_clone(
                    event_errors,
                    format!(
                        "libp2p peer record response rejected peer={requested_peer_id}{}: {err:?}",
                        response_via_peer_id
                            .map(|peer_id| format!(" via={peer_id}"))
                            .unwrap_or_default()
                    ),
                    max_error_messages,
                    "lock errors",
                );
            } else {
                if !attempt_trigger_evidence.is_empty()
                    && let Some(diagnostic) =
                        super::super::rendezvous_trigger::linked_observation_diagnostic(
                            &record,
                            &format!("peer-exchange-upstream={response_source}"),
                            discovery_observations,
                            &attempt_trigger_evidence,
                        )
                {
                    push_bounded_clone(event_errors, diagnostic, max_error_messages, "lock errors");
                }
                let _ = republish_cached_peer_record(swarm, pending_dht, &record);
            }
        }
        Ok(None) => {
            if let PendingPeerRecordRequest::CachedPeerRecord {
                ask_peer: _,
                peer_id,
                tried_proxies,
                ..
            } = kind
                && let Some(next_ask_peer) = select_cached_peer_record_proxy(
                    connected_peers,
                    peer_id,
                    local_peer_id,
                    tried_proxies.as_slice(),
                )
            {
                let started = request_cached_peer_record_via_with_triggers(
                    swarm,
                    pending_peer_record_requests,
                    pending_cached_peer_records,
                    cached_peer_record_cooldowns,
                    traffic_metrics,
                    next_ask_peer,
                    peer_id,
                    local_peer_id,
                    tried_proxies,
                    rendezvous_triggers.clone(),
                );
                if !started && let Some(triggers) = &rendezvous_triggers {
                    triggers.clear();
                }
            } else if let Some(triggers) = &rendezvous_triggers {
                triggers.clear();
            }
        }
        Err(err) => {
            if let Some(triggers) = &rendezvous_triggers {
                triggers.clear();
            }
            push_bounded_clone(
                event_errors,
                format!(
                    "libp2p peer record response decode failed peer={requested_peer_id}{}: {err:?}",
                    response_via_peer_id
                        .map(|peer_id| format!(" via={peer_id}"))
                        .unwrap_or_default()
                ),
                max_error_messages,
                "lock errors",
            );
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "Discovery state is kept explicit to preserve peer-record and routing event ordering"
)]
pub(in super::super) fn handle_peer_record_outbound_failure(
    swarm: &mut Swarm<Behaviour>,
    kind: PendingPeerRecordRequest,
    pending_peer_record_requests: &mut HashMap<
        request_response::OutboundRequestId,
        PendingPeerRecordRequest,
    >,
    pending_connected_peer_records: &mut HashSet<PeerId>,
    _connected_peer_record_cooldowns: &mut HashMap<PeerId, i64>,
    pending_cached_peer_records: &mut HashSet<PeerId>,
    cached_peer_record_cooldowns: &mut HashMap<PeerId, i64>,
    pending_cached_discovery_peers: &mut HashSet<PeerId>,
    _cached_discovery_peer_cooldowns: &mut HashMap<PeerId, i64>,
    connected_peers: &[PeerId],
    traffic_metrics: &SharedLibp2pTrafficMetrics,
    local_peer_id: PeerId,
) {
    clear_pending_peer_record_request(
        &kind,
        pending_connected_peer_records,
        pending_cached_peer_records,
        pending_cached_discovery_peers,
    );
    match kind {
        PendingPeerRecordRequest::ConnectedPeerRecord {
            peer_id,
            target_owned_route_expected,
        } => {
            // Preserve cooldown after failure.
            // Failure must not reset the target cooldown.
            if !target_owned_route_expected {
                let _ = maybe_request_cached_peer_record(
                    swarm,
                    pending_peer_record_requests,
                    pending_cached_peer_records,
                    cached_peer_record_cooldowns,
                    traffic_metrics,
                    connected_peers,
                    peer_id,
                    local_peer_id,
                );
            }
        }
        PendingPeerRecordRequest::CachedPeerRecord {
            peer_id,
            tried_proxies,
            rendezvous_triggers,
            ..
        } => {
            // Failure must not reset the target cooldown.
            if let Some(triggers) = &rendezvous_triggers {
                triggers.clear();
            }
            if let Some(next_ask_peer) = select_cached_peer_record_proxy(
                connected_peers,
                peer_id,
                local_peer_id,
                tried_proxies.as_slice(),
            ) {
                let _ = request_cached_peer_record_via_with_triggers(
                    swarm,
                    pending_peer_record_requests,
                    pending_cached_peer_records,
                    cached_peer_record_cooldowns,
                    traffic_metrics,
                    next_ask_peer,
                    peer_id,
                    local_peer_id,
                    tried_proxies,
                    None,
                );
            }
        }
        PendingPeerRecordRequest::CachedDiscoveryPeers { peer_id: _ } => {
            // Preserve cooldown after failure.
        }
    }
}

fn clear_pending_peer_record_request(
    kind: &PendingPeerRecordRequest,
    pending_connected_peer_records: &mut HashSet<PeerId>,
    pending_cached_peer_records: &mut HashSet<PeerId>,
    pending_cached_discovery_peers: &mut HashSet<PeerId>,
) {
    match kind {
        PendingPeerRecordRequest::ConnectedPeerRecord { peer_id, .. } => {
            pending_connected_peer_records.remove(peer_id);
        }
        PendingPeerRecordRequest::CachedPeerRecord { peer_id, .. } => {
            pending_cached_peer_records.remove(peer_id);
        }
        PendingPeerRecordRequest::CachedDiscoveryPeers { peer_id } => {
            pending_cached_discovery_peers.remove(peer_id);
        }
    }
}

fn republish_cached_peer_record(
    swarm: &mut Swarm<Behaviour>,
    pending_dht: &mut HashMap<kad::QueryId, PendingDhtQuery>,
    record: &SignedPeerRecord,
) -> Result<(), WorldError> {
    let key = dht_peer_record_key(
        record.record.world_id.as_str(),
        record.record.peer_id.as_str(),
    );
    let payload = to_canonical_cbor(record)?;
    if !swarm.behaviour_mut().discovery_budget.admit() {
        return Err(WorldError::NetworkProtocolUnavailable {
            protocol: "discovery work budget exhausted".into(),
        });
    }
    let query_id = match put_record_query(swarm, key, payload) {
        Ok(id) => id,
        Err(error) => {
            swarm.behaviour_mut().discovery_budget.finish_unscheduled();
            return Err(error);
        }
    };
    swarm.behaviour_mut().discovery_budget.track_dht(query_id);
    pending_dht.insert(query_id, PendingDhtQuery::PutPeerRecord { response: None });
    Ok(())
}

pub(in super::super) fn decode_cached_discovery_peers_response(
    payload: &[u8],
) -> Result<Vec<PeerId>, WorldError> {
    if payload.len() > MAX_DISCOVERY_LIST_BYTES {
        return Err(WorldError::NetworkProtocolUnavailable {
            protocol: "cached discovery list byte limit exceeded".into(),
        });
    }
    let peer_ids = super::super::discovery_list::decode(payload)?;
    let mut decoded = Vec::with_capacity(peer_ids.len());
    for peer_id in peer_ids {
        let peer_id =
            peer_id
                .parse::<PeerId>()
                .map_err(|_| WorldError::NetworkProtocolUnavailable {
                    protocol: "cached discovery peer_id must be valid".to_string(),
                })?;
        if !decoded.contains(&peer_id) {
            decoded.push(peer_id);
        }
    }
    Ok(decoded)
}
