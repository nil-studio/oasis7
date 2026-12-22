use super::durable_peer_record_publisher::LocalPeerRecordPublisher;
use super::peer_record_cache::PeerRecordCache;
use oasis7_proto::network_failure::{FailureCause, FailureOrigin, NetworkFailure};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use libp2p::gossipsub::{IdentTopic, TopicHash};
use libp2p::kad::{self, Quorum, RecordKey};
use libp2p::request_response;
use libp2p::swarm::Swarm;
use libp2p::{Multiaddr, PeerId};
use oasis7_proto::distributed_net::NetworkRequestContext;

use super::traffic_metrics::{record_gossip_outbound, record_request_outbound};
use super::{
    Behaviour, DEFAULT_SUBSCRIPTION_INBOX_MAX_MESSAGES, Keypair, Libp2pReachabilitySnapshot,
    MembershipDirectorySnapshot, NetworkMessage, NetworkRequest, PeerManagerPeerHealth, PeerRecord,
    PendingDhtQuery, PendingPeerRecordRequest, ProviderRecord, SignedPeerRecord, WorldError,
    WorldHeadAnnounce, classify_network_topic, maybe_discover_rendezvous_namespace,
    maybe_register_rendezvous_namespace, maybe_request_cached_discovery_peers, now_ms,
    publish_configured_peer_record, publish_discovery_provider, push_bounded_clone,
    put_record_query, should_republish, start_peer_discovery_query,
};

#[path = "runtime_loop_peer_health.rs"]
mod peer_health;

pub(super) use peer_health::{
    active_transport_request_peers, enforce_peer_manager_quarantine,
    filter_request_peers_by_health, filter_request_peers_by_lane, peer_requires_active_quarantine,
    refresh_peer_manager_healths, should_backfill_peer_discovery,
};
#[cfg(test)]
pub(super) use peer_health::{
    admitted_active_transport_paths, collect_quarantined_active_peers,
    dial_target_is_already_connected,
};
use peer_health::{current_request_peers, request_peer_is_connected_or_active};

pub(super) type CommandResponseSender<T> = std::sync::mpsc::Sender<Result<T, WorldError>>;
pub(super) type Handler =
    Arc<dyn Fn(&NetworkRequestContext, &[u8]) -> Result<Vec<u8>, WorldError> + Send + Sync>;
pub(super) type Admission = Arc<dyn Fn(&[u8]) -> Result<(), WorldError> + Send + Sync>;

pub(super) struct HandlerRegistration {
    pub handler: Handler,
    pub admission: Option<Admission>,
    pub authenticated: Option<Arc<super::authenticated_requests::Registration>>,
}

pub(super) enum CommandOutcome {
    Continue,
    Break,
}

pub(super) struct PendingResponse {
    pub protocol: String,
    pub response: CommandResponseSender<super::HeldBytes>,
}

pub(super) struct CommandContext<'a> {
    pub event_published: &'a Arc<Mutex<Vec<NetworkMessage>>>,
    pub event_errors: &'a Arc<Mutex<Vec<String>>>,
    pub event_listening_addrs: &'a Arc<Mutex<Vec<Multiaddr>>>,
    pub event_reachability: &'a Arc<Mutex<Libp2pReachabilitySnapshot>>,
    pub event_traffic_metrics: &'a super::SharedLibp2pTrafficMetrics,
    pub keypair: &'a Keypair,
    pub peer_record_template: Option<&'a PeerRecord>,
    pub local_peer_record_publisher: &'a Arc<Mutex<LocalPeerRecordPublisher>>,
    pub local_peer_id: PeerId,
    pub max_published_messages: usize,
    pub max_error_messages: usize,
    pub republish_interval_ms: i64,
    pub discovery_query_cooldown_ms: i64,
    pub allow_loopback_external_addrs_for_testing: bool,
}

pub(super) enum Command {
    Publish {
        topic: String,
        payload: Vec<u8>,
        response: Option<CommandResponseSender<()>>,
    },
    Subscribe {
        topic: String,
        response: CommandResponseSender<()>,
    },
    Dial(Multiaddr),
    Request {
        protocol: String,
        payload: Vec<u8>,
        providers: Vec<String>,
        deadline: Option<tokio::time::Instant>,
        response: CommandResponseSender<super::HeldBytes>,
    },
    RequestToPeer {
        protocol: String,
        payload: Vec<u8>,
        peer: PeerId,
        context: super::request_deadline::OutboundContext,
        response: CommandResponseSender<super::HeldBytes>,
    },
    RegisterAuthenticatedHandler {
        protocol: String,
        registration: super::authenticated_requests::Registration,
        response: CommandResponseSender<()>,
    },
    RegisterHandler {
        protocol: String,
        handler: Handler,
        admission: Option<Admission>,
        response: CommandResponseSender<()>,
    },
    PublishProvider(String, Option<CommandResponseSender<()>>),
    GetProviders(String, CommandResponseSender<Vec<ProviderRecord>>),
    PutWorldHead {
        key: String,
        payload: Vec<u8>,
        response: CommandResponseSender<()>,
    },
    GetWorldHead(String, CommandResponseSender<Option<WorldHeadAnnounce>>),
    PutMembershipDirectory {
        key: String,
        payload: Vec<u8>,
        response: CommandResponseSender<()>,
    },
    GetMembershipDirectory {
        key: String,
        response: CommandResponseSender<Option<MembershipDirectorySnapshot>>,
    },
    PutPeerRecord {
        key: String,
        payload: Vec<u8>,
        response: CommandResponseSender<()>,
    },
    GetPeerRecord {
        key: String,
        peer_id: PeerId,
        response: CommandResponseSender<Option<SignedPeerRecord>>,
    },
    RefreshPeerDiscovery,
    RepublishProviders,
    Shutdown,
}

pub(super) struct CommandStateRefs<'a> {
    pub subscriptions: &'a mut HashSet<String>,
    pub topic_map: &'a mut HashMap<TopicHash, String>,
    pub topic_inbox_limits: &'a mut HashMap<String, usize>,
    pub handlers: &'a mut HashMap<String, HandlerRegistration>,
    pub pending: &'a mut HashMap<request_response::OutboundRequestId, PendingResponse>,
    pub pending_peer_record_requests:
        &'a mut HashMap<request_response::OutboundRequestId, PendingPeerRecordRequest>,
    pub pending_dht: &'a mut HashMap<kad::QueryId, PendingDhtQuery>,
    pub peers: &'a mut Vec<PeerId>,
    pub provider_keys: &'a mut HashMap<String, i64>,
    pub discovered_peer_records: &'a PeerRecordCache,
    pub peer_healths_by_id: &'a HashMap<PeerId, PeerManagerPeerHealth>,
    pub pending_cached_discovery_peers: &'a mut HashSet<PeerId>,
    pub cached_discovery_peer_cooldowns: &'a mut HashMap<PeerId, i64>,
    pub pending_rendezvous_registers: &'a mut HashSet<PeerId>,
    pub pending_rendezvous_discovers: &'a mut HashSet<PeerId>,
    pub registered_rendezvous_nodes: &'a HashSet<PeerId>,
    pub rendezvous_cookies: &'a HashMap<PeerId, libp2p::rendezvous::Cookie>,
    pub peer_record_last_published_at_ms: &'a mut Option<i64>,
    pub peer_discovery_query_last_started_at_ms: &'a mut Option<i64>,
}

pub(super) fn handle_command(
    swarm: &mut Swarm<Behaviour>,
    command: Option<Command>,
    state: CommandStateRefs<'_>,
    ctx: &CommandContext<'_>,
) -> CommandOutcome {
    let CommandStateRefs {
        subscriptions,
        topic_map,
        topic_inbox_limits,
        handlers,
        pending,
        pending_peer_record_requests,
        pending_dht,
        peers,
        provider_keys,
        discovered_peer_records,
        peer_healths_by_id,
        pending_cached_discovery_peers,
        cached_discovery_peer_cooldowns,
        pending_rendezvous_registers,
        pending_rendezvous_discovers,
        registered_rendezvous_nodes,
        rendezvous_cookies,
        peer_record_last_published_at_ms,
        peer_discovery_query_last_started_at_ms,
    } = state;

    if super::request_deadline::reject_expired_command(command.as_ref()) {
        return CommandOutcome::Continue;
    }
    match command {
        Some(Command::Publish {
            topic,
            payload,
            response,
        }) => {
            let payload_len = payload.len();
            let message = NetworkMessage {
                topic: topic.clone(),
                payload: payload.clone(),
            };
            let topic_handle = IdentTopic::new(&topic);
            match swarm
                .behaviour_mut()
                .gossipsub
                .publish(topic_handle, payload)
            {
                Ok(_) => {
                    push_bounded_clone(
                        ctx.event_published,
                        message,
                        ctx.max_published_messages,
                        "lock published",
                    );
                    record_gossip_outbound(ctx.event_traffic_metrics, topic.as_str(), payload_len);
                    if let Some(response) = response {
                        let _ = response.send(Ok(()));
                    }
                }
                Err(err) => {
                    let error = WorldError::NetworkProtocolUnavailable {
                        protocol: format!("libp2p publish failed topic={topic}: {err}"),
                    }
                    .with_network_failure(NetworkFailure::observed(
                        FailureOrigin::Publish,
                        FailureCause::Unknown,
                        None,
                    ));
                    push_bounded_clone(
                        ctx.event_errors,
                        format!("libp2p publish failed topic={topic}: {err}"),
                        ctx.max_error_messages,
                        "lock errors",
                    );
                    if let Some(response) = response {
                        let _ = response.send(Err(error));
                    }
                }
            }
            CommandOutcome::Continue
        }
        Some(Command::Subscribe { topic, response }) => {
            if subscriptions.insert(topic.clone()) {
                let topic_handle = IdentTopic::new(topic.clone());
                match swarm.behaviour_mut().gossipsub.subscribe(&topic_handle) {
                    Ok(_) => {
                        let inbox_limit = classify_network_topic(topic.as_str())
                            .map(|lane| lane.default_subscription_inbox_messages())
                            .unwrap_or(DEFAULT_SUBSCRIPTION_INBOX_MAX_MESSAGES);
                        topic_inbox_limits.insert(topic.clone(), inbox_limit);
                        topic_map.insert(topic_handle.hash(), topic);
                        let _ = response.send(Ok(()));
                    }
                    Err(err) => {
                        subscriptions.remove(&topic);
                        let error = WorldError::NetworkProtocolUnavailable {
                            protocol: format!("libp2p subscribe failed topic={topic}: {err}"),
                        };
                        push_bounded_clone(
                            ctx.event_errors,
                            format!("libp2p subscribe failed topic={topic}: {err}"),
                            ctx.max_error_messages,
                            "lock errors",
                        );
                        let _ = response.send(Err(error));
                    }
                }
            } else {
                let _ = response.send(Ok(()));
            }
            CommandOutcome::Continue
        }
        Some(Command::Dial(addr)) => {
            if let (Some(peer_id), _) = super::swarm_behaviour::split_peer_id(addr.clone())
                && (peers.contains(&peer_id) || swarm.is_connected(&peer_id))
            {
                return CommandOutcome::Continue;
            }
            if let Err(err) = super::dial_addr_with_optional_peer_id(swarm, addr) {
                push_bounded_clone(
                    ctx.event_errors,
                    format!("libp2p dial failed: {err}"),
                    ctx.max_error_messages,
                    "lock errors",
                );
            }
            CommandOutcome::Continue
        }
        Some(Command::Request {
            protocol,
            payload,
            providers,
            deadline,
            response,
        }) => {
            let connected_request_peers =
                current_request_peers(peers.as_slice(), swarm, peer_healths_by_id);
            if connected_request_peers.is_empty() {
                if providers.is_empty() {
                    if let Some(handler) = handlers.get(&protocol) {
                        let result = super::request_deadline::dispatch_local_handler(
                            handler, &payload, deadline,
                        );
                        let _ = response.send(result.map(super::HeldBytes::unheld));
                    } else {
                        let _ = response.send(Err(WorldError::NetworkProtocolUnavailable {
                            protocol: protocol.clone(),
                        }
                        .with_network_failure(NetworkFailure::observed(
                            FailureOrigin::LocalTransport,
                            FailureCause::MissingHandler,
                            Some(&protocol),
                        ))));
                    }
                } else {
                    let _ = response.send(Err(WorldError::NetworkProtocolUnavailable {
                        protocol: format!("no connected providers for protocol {protocol}"),
                    }
                    .with_network_failure(NetworkFailure::observed(
                        FailureOrigin::ProviderRouting,
                        FailureCause::ConnectionGap,
                        Some(&protocol),
                    ))));
                }
                return CommandOutcome::Continue;
            }
            let using_provider_subset = !providers.is_empty();
            let mut candidate_peers: Vec<PeerId> = Vec::new();
            if using_provider_subset {
                for provider in providers {
                    if let Ok(peer_id) = provider.parse::<PeerId>()
                        && connected_request_peers.contains(&peer_id)
                    {
                        candidate_peers.push(peer_id);
                    }
                }
                if candidate_peers.is_empty() {
                    let _ = response.send(Err(WorldError::NetworkProtocolUnavailable {
                        protocol: format!("no connected providers for protocol {protocol}"),
                    }
                    .with_network_failure(NetworkFailure::observed(
                        FailureOrigin::ProviderRouting,
                        FailureCause::ConnectionGap,
                        Some(&protocol),
                    ))));
                    return CommandOutcome::Continue;
                }
            } else {
                candidate_peers = connected_request_peers;
            }
            candidate_peers = filter_request_peers_by_health(candidate_peers, peer_healths_by_id);
            candidate_peers = filter_request_peers_by_lane(
                candidate_peers,
                protocol.as_str(),
                discovered_peer_records,
            );
            if candidate_peers.is_empty() {
                let _ = response.send(Err(WorldError::NetworkProtocolUnavailable {
                    protocol: if using_provider_subset {
                        format!("no healthy connected providers for protocol {protocol}")
                    } else {
                        format!("no healthy provider for protocol {protocol}")
                    },
                }
                .with_network_failure(NetworkFailure::observed(
                    FailureOrigin::ProviderRouting,
                    FailureCause::ConnectionGap,
                    Some(&protocol),
                ))));
                return CommandOutcome::Continue;
            }
            let peer = candidate_peers[0];
            let payload_len = payload.len();
            let pending_protocol = protocol.clone();
            record_request_outbound(ctx.event_traffic_metrics, protocol.as_str(), payload_len);
            let request = NetworkRequest { protocol, payload };
            let request_id = swarm
                .behaviour_mut()
                .send_rr_request(&peer, request, deadline);
            pending.insert(
                request_id,
                PendingResponse {
                    protocol: pending_protocol,
                    response,
                },
            );
            CommandOutcome::Continue
        }
        Some(Command::RequestToPeer {
            protocol,
            payload,
            peer,
            context,
            response,
        }) => {
            if !request_peer_is_connected_or_active(
                peer,
                peers.as_slice(),
                swarm,
                peer_healths_by_id,
            ) {
                let _ = response.send(Err(WorldError::NetworkProtocolUnavailable {
                    protocol: format!("peer {peer} is not connected for protocol {protocol}"),
                }
                .with_network_failure(NetworkFailure::observed(
                    FailureOrigin::LocalTransport,
                    FailureCause::ConnectionGap,
                    Some(&protocol),
                ))));
                return CommandOutcome::Continue;
            }
            if let Some(exchange) = &context.exchange
                && let Err(error) = exchange.admit()
            {
                let error = super::outbound_failure::request_failure_world_error(
                    request_response::OutboundFailure::Io(error),
                    "encoded exchange admission failed".into(),
                );
                let facts = error.network_failure(Some(&protocol));
                let _ = response.send(Err(error.with_network_failure(facts)));
                return CommandOutcome::Continue;
            }
            let payload_len = payload.len();
            let pending_protocol = protocol.clone();
            record_request_outbound(ctx.event_traffic_metrics, protocol.as_str(), payload_len);
            let request_id = swarm.behaviour_mut().send_rr_request_with_exchange(
                &peer,
                NetworkRequest { protocol, payload },
                context,
            );
            pending.insert(
                request_id,
                PendingResponse {
                    protocol: pending_protocol,
                    response,
                },
            );
            CommandOutcome::Continue
        }
        Some(Command::RegisterAuthenticatedHandler {
            protocol,
            registration,
            response,
        }) => {
            let result = super::authenticated_requests::install(handlers, protocol, registration);
            let _ = response.send(result);
            CommandOutcome::Continue
        }
        Some(Command::RegisterHandler {
            protocol,
            handler,
            admission,
            response,
        }) => {
            if super::authenticated_requests::reserved(&protocol) {
                let _ = response.send(Err(super::authenticated_requests::rejected(
                    "reserved authenticated namespace",
                )));
                return CommandOutcome::Continue;
            }
            handlers.insert(
                protocol,
                HandlerRegistration {
                    handler,
                    admission,
                    authenticated: None,
                },
            );
            let _ = response.send(Ok(()));
            CommandOutcome::Continue
        }
        Some(Command::PublishProvider(key, response)) => {
            let dht_key = RecordKey::new(&key);
            match swarm.behaviour_mut().kademlia.start_providing(dht_key) {
                Ok(query_id) => {
                    provider_keys.insert(key, now_ms());
                    pending_dht.insert(query_id, PendingDhtQuery::PublishProvider { response });
                }
                Err(err) => {
                    if let Some(response) = response {
                        let _ = response.send(Err(WorldError::NetworkProtocolUnavailable {
                            protocol: format!("kad start_providing failed: {err}"),
                        }));
                    }
                }
            }
            CommandOutcome::Continue
        }
        Some(Command::GetProviders(key, response)) => {
            let dht_key = RecordKey::new(&key);
            let query_id = swarm.behaviour_mut().kademlia.get_providers(dht_key);
            pending_dht.insert(
                query_id,
                PendingDhtQuery::GetProviders {
                    response: Some(response),
                    providers: HashSet::new(),
                    error: None,
                },
            );
            CommandOutcome::Continue
        }
        Some(Command::PutWorldHead {
            key,
            payload,
            response,
        }) => {
            let dht_key = RecordKey::new(&key);
            let record = kad::Record {
                key: dht_key,
                value: payload,
                publisher: None,
                expires: None,
            };
            match swarm
                .behaviour_mut()
                .kademlia
                .put_record(record, Quorum::One)
            {
                Ok(query_id) => {
                    pending_dht.insert(
                        query_id,
                        PendingDhtQuery::PutWorldHead {
                            response: Some(response),
                        },
                    );
                }
                Err(err) => {
                    let _ = response.send(Err(WorldError::NetworkProtocolUnavailable {
                        protocol: format!("kad put_record failed: {err}"),
                    }));
                }
            }
            CommandOutcome::Continue
        }
        Some(Command::GetWorldHead(key, response)) => {
            let dht_key = RecordKey::new(&key);
            let query_id = swarm.behaviour_mut().kademlia.get_record(dht_key);
            pending_dht.insert(
                query_id,
                PendingDhtQuery::GetWorldHead {
                    response: Some(response),
                    head: None,
                    error: None,
                },
            );
            CommandOutcome::Continue
        }
        Some(Command::PutMembershipDirectory {
            key,
            payload,
            response,
        }) => {
            let dht_key = RecordKey::new(&key);
            let record = kad::Record {
                key: dht_key,
                value: payload,
                publisher: None,
                expires: None,
            };
            match swarm
                .behaviour_mut()
                .kademlia
                .put_record(record, Quorum::One)
            {
                Ok(query_id) => {
                    pending_dht.insert(
                        query_id,
                        PendingDhtQuery::PutMembershipDirectory {
                            response: Some(response),
                        },
                    );
                }
                Err(err) => {
                    let _ = response.send(Err(WorldError::NetworkProtocolUnavailable {
                        protocol: format!("kad put_record failed: {err}"),
                    }));
                }
            }
            CommandOutcome::Continue
        }
        Some(Command::GetMembershipDirectory { key, response }) => {
            let dht_key = RecordKey::new(&key);
            let query_id = swarm.behaviour_mut().kademlia.get_record(dht_key);
            pending_dht.insert(
                query_id,
                PendingDhtQuery::GetMembershipDirectory {
                    response: Some(response),
                    snapshot: None,
                    error: None,
                },
            );
            CommandOutcome::Continue
        }
        Some(Command::PutPeerRecord {
            key,
            payload,
            response,
        }) => {
            match put_record_query(swarm, key, payload) {
                Ok(query_id) => {
                    pending_dht.insert(
                        query_id,
                        PendingDhtQuery::PutPeerRecord {
                            response: Some(response),
                        },
                    );
                }
                Err(err) => {
                    let _ = response.send(Err(err));
                }
            }
            CommandOutcome::Continue
        }
        Some(Command::GetPeerRecord {
            key,
            peer_id,
            response,
        }) => {
            let dht_key = RecordKey::new(&key);
            let query_id = swarm.behaviour_mut().kademlia.get_record(dht_key);
            pending_dht.insert(
                query_id,
                PendingDhtQuery::get_peer_record(peer_id, response),
            );
            CommandOutcome::Continue
        }
        Some(Command::RefreshPeerDiscovery) => {
            if let Some(template) = ctx.peer_record_template {
                let now = now_ms();
                let should_refresh_peer_record = peer_record_last_published_at_ms
                    .map(|last_ms| {
                        ctx.republish_interval_ms > 0
                            && should_republish(last_ms, now, ctx.republish_interval_ms)
                    })
                    .unwrap_or(true);
                if should_refresh_peer_record
                    && publish_configured_peer_record(
                        swarm,
                        pending_dht,
                        ctx.keypair,
                        template,
                        ctx.event_listening_addrs,
                        ctx.event_reachability,
                        ctx.allow_loopback_external_addrs_for_testing,
                        ctx.local_peer_record_publisher,
                        None,
                    )
                    .is_ok()
                {
                    *peer_record_last_published_at_ms = Some(now);
                }
                let provider_key =
                    oasis7_proto::distributed::dht_peer_discovery_key(template.world_id.as_str());
                let should_refresh_discovery_provider = provider_keys
                    .get(&provider_key)
                    .copied()
                    .map(|last_ms| {
                        ctx.republish_interval_ms > 0
                            && should_republish(last_ms, now, ctx.republish_interval_ms)
                    })
                    .unwrap_or(true);
                if should_refresh_discovery_provider {
                    publish_discovery_provider(swarm, provider_keys, template.world_id.as_str());
                }
                let connected_peers = peers.clone();
                let should_backfill_discovery = should_backfill_peer_discovery(
                    connected_peers.as_slice(),
                    discovered_peer_records,
                    ctx.local_peer_id,
                );
                if should_backfill_discovery {
                    start_peer_discovery_query(
                        swarm,
                        pending_dht,
                        template,
                        peer_discovery_query_last_started_at_ms,
                        now,
                        ctx.discovery_query_cooldown_ms,
                    );
                }
                for peer_id in connected_peers {
                    if should_backfill_discovery {
                        maybe_request_cached_discovery_peers(
                            swarm,
                            pending_peer_record_requests,
                            pending_cached_discovery_peers,
                            cached_discovery_peer_cooldowns,
                            ctx.event_traffic_metrics,
                            peer_id,
                            ctx.local_peer_id,
                        );
                    }
                    if let Err(err) = maybe_register_rendezvous_namespace(
                        swarm,
                        pending_rendezvous_registers,
                        registered_rendezvous_nodes,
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
                        swarm,
                        pending_rendezvous_discovers,
                        rendezvous_cookies,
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
                }
            }
            CommandOutcome::Continue
        }
        Some(Command::RepublishProviders) => {
            if ctx.republish_interval_ms > 0 {
                let now = now_ms();
                let keys: Vec<String> = provider_keys
                    .iter()
                    .filter_map(|(key, last_publish)| {
                        if should_republish(*last_publish, now, ctx.republish_interval_ms) {
                            Some(key.clone())
                        } else {
                            None
                        }
                    })
                    .collect();
                for key in keys {
                    let dht_key = RecordKey::new(&key);
                    if swarm
                        .behaviour_mut()
                        .kademlia
                        .start_providing(dht_key)
                        .is_ok()
                    {
                        provider_keys.insert(key, now);
                    }
                }
                if let Some(template) = ctx.peer_record_template
                    && peer_record_last_published_at_ms
                        .map(|last_ms| should_republish(last_ms, now, ctx.republish_interval_ms))
                        .unwrap_or(true)
                    && publish_configured_peer_record(
                        swarm,
                        pending_dht,
                        ctx.keypair,
                        template,
                        ctx.event_listening_addrs,
                        ctx.event_reachability,
                        ctx.allow_loopback_external_addrs_for_testing,
                        ctx.local_peer_record_publisher,
                        None,
                    )
                    .is_ok()
                {
                    publish_discovery_provider(swarm, provider_keys, template.world_id.as_str());
                    *peer_record_last_published_at_ms = Some(now);
                }
            }
            CommandOutcome::Continue
        }
        Some(Command::Shutdown) | None => CommandOutcome::Break,
    }
}
