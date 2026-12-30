//! Oasis7 thin Rendezvous client behaviour over `/rendezvous/1.0.0`.
//!
//! Preserves exact wire compatibility with upstream `libp2p::rendezvous` while
//! exposing outbound request IDs, optional automatic external-address refresh,
//! and fail-closed `InternalError` termination on unexpected response kinds.

use std::{
    collections::{HashMap, VecDeque},
    fmt, iter,
    task::{Context, Poll},
    time::Duration,
};

use futures::{
    future::{BoxFuture, FutureExt},
    stream::{FuturesUnordered, StreamExt},
};
use libp2p::{
    core::{Endpoint, Multiaddr, PeerRecord, transport::PortUse},
    identity::{Keypair, PeerId, SigningError},
    rendezvous::{Cookie, ErrorCode, Namespace, PROTOCOL_NAME, Registration, Ttl},
    request_response::{self, OutboundRequestId, ProtocolSupport},
    swarm::{
        ConnectionDenied, ConnectionId, ExternalAddresses, FromSwarm, NetworkBehaviour, THandler,
        THandlerInEvent, THandlerOutEvent, ToSwarm,
    },
};

#[path = "rendezvous_wire_codec.rs"]
mod wire_codec;
pub(super) use self::wire_codec::{Codec, Message, NewRegistration};
#[cfg(test)]
use self::wire_codec::{encode_varint_usize, read_frame};

const MAX_MESSAGE_LEN_BYTES: usize = 1024 * 1024;
const MAX_DISCOVERED_TTL_SECS: u64 = 31_556_952;

pub(super) struct Behaviour {
    events: VecDeque<ToSwarm<<Self as NetworkBehaviour>::ToSwarm, THandlerInEvent<Self>>>,
    inner: request_response::Behaviour<Codec>,
    keypair: Keypair,
    automatic_registration_refresh: bool,
    waiting_for_register: HashMap<OutboundRequestId, (PeerId, Namespace)>,
    waiting_for_discovery: HashMap<OutboundRequestId, (PeerId, Option<Namespace>)>,
    discovered_peers: HashMap<PeerId, HashMap<Namespace, Vec<Multiaddr>>>,
    registered_namespaces: HashMap<(PeerId, Namespace), Ttl>,
    expiring_registrations: FuturesUnordered<BoxFuture<'static, (PeerId, Namespace)>>,
    external_addresses: ExternalAddresses,
}

impl Behaviour {
    pub(super) fn new(keypair: Keypair) -> Self {
        Self {
            events: VecDeque::new(),
            inner: request_response::Behaviour::with_codec(
                Codec,
                iter::once((PROTOCOL_NAME, ProtocolSupport::Outbound)),
                request_response::Config::default(),
            ),
            keypair,
            automatic_registration_refresh: true,
            waiting_for_register: HashMap::new(),
            waiting_for_discovery: HashMap::new(),
            discovered_peers: HashMap::new(),
            registered_namespaces: HashMap::new(),
            expiring_registrations: FuturesUnordered::from_iter(vec![
                futures::future::pending().boxed(),
            ]),
            external_addresses: ExternalAddresses::default(),
        }
    }

    /// Enable or disable registration refreshes triggered by external-address changes.
    ///
    /// Address tracking remains enabled, and address events continue to be forwarded to the
    /// inner request-response behaviour regardless of this setting.
    pub(super) fn with_automatic_registration_refresh(mut self, enabled: bool) -> Self {
        self.automatic_registration_refresh = enabled;
        self
    }

    pub(super) fn external_addresses(&self) -> impl Iterator<Item = &Multiaddr> {
        self.external_addresses.iter()
    }

    pub(super) fn register(
        &mut self,
        namespace: Namespace,
        rendezvous_node: PeerId,
        ttl: Option<Ttl>,
    ) -> Result<(), RegisterError> {
        self.register_with_request_id(namespace, rendezvous_node, ttl)
            .map(|_| ())
    }

    pub(super) fn register_with_request_id(
        &mut self,
        namespace: Namespace,
        rendezvous_node: PeerId,
        ttl: Option<Ttl>,
    ) -> Result<OutboundRequestId, RegisterError> {
        let external_addresses = self.external_addresses.iter().cloned().collect::<Vec<_>>();
        if external_addresses.is_empty() {
            return Err(RegisterError::NoExternalAddresses);
        }

        let peer_record = PeerRecord::new(&self.keypair, external_addresses)?;
        let req_id = self.inner.send_request(
            &rendezvous_node,
            Message::Register(NewRegistration {
                namespace: namespace.clone(),
                record: peer_record,
                ttl,
            }),
        );
        self.waiting_for_register
            .insert(req_id, (rendezvous_node, namespace));

        Ok(req_id)
    }

    #[cfg(test)]
    pub(super) fn unregister(&mut self, namespace: Namespace, rendezvous_node: PeerId) {
        self.registered_namespaces
            .retain(|(rz_node, ns), _| !(rz_node == &rendezvous_node && ns == &namespace));

        self.inner
            .send_request(&rendezvous_node, Message::Unregister(namespace));
    }

    #[cfg(test)]
    pub(super) fn discover(
        &mut self,
        namespace: Option<Namespace>,
        cookie: Option<Cookie>,
        limit: Option<u64>,
        rendezvous_node: PeerId,
    ) {
        self.discover_with_request_id(namespace, cookie, limit, rendezvous_node);
    }

    pub(super) fn discover_with_request_id(
        &mut self,
        namespace: Option<Namespace>,
        cookie: Option<Cookie>,
        limit: Option<u64>,
        rendezvous_node: PeerId,
    ) -> OutboundRequestId {
        let req_id = self.inner.send_request(
            &rendezvous_node,
            Message::Discover {
                namespace: namespace.clone(),
                cookie,
                limit,
            },
        );
        self.waiting_for_discovery
            .insert(req_id, (rendezvous_node, namespace));
        req_id
    }
}

#[derive(Debug)]
pub(super) enum RegisterError {
    NoExternalAddresses,
    FailedToMakeRecord(SigningError),
}

impl fmt::Display for RegisterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoExternalAddresses => {
                f.write_str("We don't know about any externally reachable addresses of ours")
            }
            Self::FailedToMakeRecord(_) => f.write_str("Failed to make a new PeerRecord"),
        }
    }
}

impl std::error::Error for RegisterError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NoExternalAddresses => None,
            Self::FailedToMakeRecord(err) => Some(err),
        }
    }
}

impl From<SigningError> for RegisterError {
    fn from(err: SigningError) -> Self {
        Self::FailedToMakeRecord(err)
    }
}

#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
pub(super) enum Event {
    Discovered {
        request_id: OutboundRequestId,
        rendezvous_node: PeerId,
        registrations: Vec<Registration>,
        cookie: Cookie,
    },
    DiscoverFailed {
        request_id: OutboundRequestId,
        rendezvous_node: PeerId,
        namespace: Option<Namespace>,
        error: ErrorCode,
    },
    Registered {
        request_id: OutboundRequestId,
        rendezvous_node: PeerId,
        ttl: Ttl,
        #[cfg_attr(
            not(test),
            expect(
                dead_code,
                reason = "Preserves upstream Event::Registered namespace field for protocol tests"
            )
        )]
        namespace: Namespace,
    },
    RegisterFailed {
        request_id: OutboundRequestId,
        rendezvous_node: PeerId,
        namespace: Namespace,
        error: ErrorCode,
    },
    Expired {
        peer: PeerId,
    },
}

impl NetworkBehaviour for Behaviour {
    type ConnectionHandler =
        <request_response::Behaviour<Codec> as NetworkBehaviour>::ConnectionHandler;
    type ToSwarm = Event;

    fn handle_established_inbound_connection(
        &mut self,
        connection_id: ConnectionId,
        peer: PeerId,
        local_addr: &Multiaddr,
        remote_addr: &Multiaddr,
    ) -> Result<THandler<Self>, ConnectionDenied> {
        self.inner.handle_established_inbound_connection(
            connection_id,
            peer,
            local_addr,
            remote_addr,
        )
    }

    fn handle_established_outbound_connection(
        &mut self,
        connection_id: ConnectionId,
        peer: PeerId,
        addr: &Multiaddr,
        role_override: Endpoint,
        port_use: PortUse,
    ) -> Result<THandler<Self>, ConnectionDenied> {
        self.inner.handle_established_outbound_connection(
            connection_id,
            peer,
            addr,
            role_override,
            port_use,
        )
    }

    fn on_connection_handler_event(
        &mut self,
        peer_id: PeerId,
        connection_id: ConnectionId,
        event: THandlerOutEvent<Self>,
    ) {
        self.inner
            .on_connection_handler_event(peer_id, connection_id, event);
    }

    fn on_swarm_event(&mut self, event: FromSwarm) {
        let changed = self.external_addresses.on_swarm_event(&event);
        self.inner.on_swarm_event(event);

        if self.automatic_registration_refresh
            && changed
            && self.external_addresses.iter().count() > 0
        {
            let registered = self.registered_namespaces.clone();
            for ((rz_node, ns), ttl) in registered {
                if let Err(err) = self.register(ns, rz_node, Some(ttl)) {
                    tracing::warn!("refreshing registration failed: {err}");
                }
            }
        }
    }

    #[tracing::instrument(level = "trace", name = "NetworkBehaviour::poll", skip(self, cx))]
    fn poll(
        &mut self,
        cx: &mut Context<'_>,
    ) -> Poll<ToSwarm<Self::ToSwarm, THandlerInEvent<Self>>> {
        loop {
            if let Some(event) = self.events.pop_front() {
                return Poll::Ready(event);
            }

            match self.inner.poll(cx) {
                Poll::Ready(ToSwarm::GenerateEvent(request_response::Event::Message {
                    message:
                        request_response::Message::Response {
                            request_id,
                            response,
                        },
                    ..
                })) => {
                    if let Some(event) = self.handle_response(&request_id, response) {
                        return Poll::Ready(ToSwarm::GenerateEvent(event));
                    }
                    continue;
                }
                Poll::Ready(ToSwarm::GenerateEvent(request_response::Event::OutboundFailure {
                    request_id,
                    ..
                })) => {
                    if let Some(event) = self.event_for_outbound_failure(&request_id) {
                        return Poll::Ready(ToSwarm::GenerateEvent(event));
                    }
                    continue;
                }
                Poll::Ready(ToSwarm::GenerateEvent(
                    request_response::Event::InboundFailure { .. }
                    | request_response::Event::ResponseSent { .. }
                    | request_response::Event::Message {
                        message: request_response::Message::Request { .. },
                        ..
                    },
                )) => {
                    tracing::debug!(
                        "ignoring unexpected inbound event on outbound-only rendezvous client"
                    );
                    continue;
                }
                Poll::Ready(other) => {
                    let new_to_swarm =
                        other.map_out(|_| unreachable!("GenerateEvent variants handled above"));
                    return Poll::Ready(new_to_swarm);
                }
                Poll::Pending => {}
            }

            if let Poll::Ready(Some((peer, expired_registration))) =
                self.expiring_registrations.poll_next_unpin(cx)
            {
                let Some(registrations) = self.discovered_peers.get_mut(&peer) else {
                    continue;
                };
                registrations.remove(&expired_registration);
                if registrations.is_empty() {
                    self.discovered_peers.remove(&peer);
                }
                return Poll::Ready(ToSwarm::GenerateEvent(Event::Expired { peer }));
            }

            return Poll::Pending;
        }
    }

    fn handle_pending_outbound_connection(
        &mut self,
        _connection_id: ConnectionId,
        maybe_peer: Option<PeerId>,
        _addresses: &[Multiaddr],
        _effective_role: Endpoint,
    ) -> Result<Vec<Multiaddr>, ConnectionDenied> {
        let addrs = maybe_peer
            .map(|peer| self.discovered_peer_addrs(&peer).cloned().collect())
            .unwrap_or_default();
        Ok(addrs)
    }
}

impl Behaviour {
    fn event_for_outbound_failure(&mut self, req_id: &OutboundRequestId) -> Option<Event> {
        if let Some((rendezvous_node, namespace)) = self.waiting_for_register.remove(req_id) {
            return Some(Event::RegisterFailed {
                request_id: *req_id,
                rendezvous_node,
                namespace,
                error: ErrorCode::Unavailable,
            });
        }

        if let Some((rendezvous_node, namespace)) = self.waiting_for_discovery.remove(req_id) {
            return Some(Event::DiscoverFailed {
                request_id: *req_id,
                rendezvous_node,
                namespace,
                error: ErrorCode::Unavailable,
            });
        }

        None
    }

    fn handle_response(
        &mut self,
        request_id: &OutboundRequestId,
        response: Message,
    ) -> Option<Event> {
        match response {
            Message::RegisterResponse(Ok(ttl)) => {
                let Some((rendezvous_node, namespace)) =
                    self.waiting_for_register.remove(request_id)
                else {
                    return self.event_for_unexpected_response(request_id);
                };
                if self.automatic_registration_refresh {
                    self.registered_namespaces
                        .insert((rendezvous_node, namespace.clone()), ttl);
                }
                Some(Event::Registered {
                    request_id: *request_id,
                    rendezvous_node,
                    ttl,
                    namespace,
                })
            }
            Message::RegisterResponse(Err(error_code)) => {
                let Some((rendezvous_node, namespace)) =
                    self.waiting_for_register.remove(request_id)
                else {
                    return self.event_for_unexpected_response(request_id);
                };
                Some(Event::RegisterFailed {
                    request_id: *request_id,
                    rendezvous_node,
                    namespace,
                    error: error_code,
                })
            }
            Message::DiscoverResponse(Ok((registrations, cookie))) => {
                let Some((rendezvous_node, _ns)) = self.waiting_for_discovery.remove(request_id)
                else {
                    return self.event_for_unexpected_response(request_id);
                };
                for registration in &registrations {
                    let peer_id = registration.record.peer_id();
                    let addresses = registration.record.addresses();
                    let namespace = registration.namespace.clone();
                    let ttl = registration.ttl.min(MAX_DISCOVERED_TTL_SECS);

                    let new_addr_events = addresses
                        .iter()
                        .filter_map(|address| {
                            if self.discovered_peer_addrs(&peer_id).any(|a| a == address) {
                                return None;
                            }
                            Some(ToSwarm::NewExternalAddrOfPeer {
                                peer_id,
                                address: address.clone(),
                            })
                        })
                        .collect::<Vec<_>>();
                    self.events.extend(new_addr_events);

                    self.discovered_peers
                        .entry(peer_id)
                        .or_default()
                        .insert(namespace.clone(), addresses.to_owned());

                    self.expiring_registrations.push(
                        async move {
                            futures_timer::Delay::new(Duration::from_secs(ttl)).await;
                            (peer_id, namespace)
                        }
                        .boxed(),
                    );
                }

                Some(Event::Discovered {
                    request_id: *request_id,
                    rendezvous_node,
                    registrations,
                    cookie,
                })
            }
            Message::DiscoverResponse(Err(error_code)) => {
                let Some((rendezvous_node, ns)) = self.waiting_for_discovery.remove(request_id)
                else {
                    return self.event_for_unexpected_response(request_id);
                };
                Some(Event::DiscoverFailed {
                    request_id: *request_id,
                    rendezvous_node,
                    namespace: ns,
                    error: error_code,
                })
            }
            Message::Register(_) | Message::Unregister(_) | Message::Discover { .. } => {
                self.event_for_unexpected_response(request_id)
            }
        }
    }

    fn event_for_unexpected_response(&mut self, request_id: &OutboundRequestId) -> Option<Event> {
        if let Some((rendezvous_node, namespace)) = self.waiting_for_register.remove(request_id) {
            return Some(Event::RegisterFailed {
                request_id: *request_id,
                rendezvous_node,
                namespace,
                error: ErrorCode::InternalError,
            });
        }

        self.waiting_for_discovery
            .remove(request_id)
            .map(|(rendezvous_node, namespace)| Event::DiscoverFailed {
                request_id: *request_id,
                rendezvous_node,
                namespace,
                error: ErrorCode::InternalError,
            })
    }

    fn discovered_peer_addrs(&self, peer: &PeerId) -> impl Iterator<Item = &Multiaddr> {
        self.discovered_peers
            .get(peer)
            .map(|addrs| addrs.values().flatten())
            .unwrap_or_default()
    }
}

#[cfg(test)]
#[path = "rendezvous_client_tests.rs"]
mod tests;
