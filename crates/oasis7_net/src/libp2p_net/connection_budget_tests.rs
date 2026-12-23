use super::*;
use crate::libp2p_net::{
    receiver_floor::PeerRecordReceiver,
    swarm_behaviour::{Behaviour, BehaviourEvent, build_swarm_with_receiver},
    wire_bytes::init_shared_wire_byte_counters,
};
use futures::{
    StreamExt,
    future::{Either, select},
};
use libp2p::{
    Transport,
    identity::Keypair,
    multiaddr::Protocol,
    relay,
    swarm::{
        Config, DialError, ListenError, Swarm, SwarmEvent,
        dial_opts::{DialOpts, PeerCondition},
    },
};

fn limits() -> ConnectionLimits {
    ConnectionLimits {
        total: 3,
        pending: 2,
        inbound_unknown: 1,
        outbound: 2,
        per_peer: 1,
        handshake_timeout: Duration::from_secs(3),
    }
}

fn occupancy(budget: &ConnectionBudget, peer: PeerId) -> (usize, [u32; 2], u32) {
    let state = budget.0.state.lock().unwrap();
    (state.entries.len(), state.pending, state.for_peer(peer))
}

fn dial_for(peer: PeerId, address: Multiaddr) -> DialOpts {
    DialOpts::peer_id(peer)
        .condition(PeerCondition::Always)
        .addresses(vec![address])
        // Repeated TCP dials must be separate sockets so authentication is exercised.
        .allocate_new_port()
        .build()
}

#[test]
fn opposite_pending_lanes_share_capacity_and_authentication_preserves_occupancy() {
    let budget = ConnectionBudget::new(limits()).unwrap();
    let peer = Keypair::generate_ed25519().public().to_peer_id();
    let address: Multiaddr = "/ip4/127.0.0.1/tcp/1".parse().unwrap();
    let incoming = dial_for(peer, address.clone()).connection_id();
    let outgoing = dial_for(peer, address.clone()).connection_id();
    let other = dial_for(peer, address.clone()).connection_id();
    let replacement = AttemptKey::Inbound(dial_for(peer, address.clone()).connection_id());
    let inbound = AttemptKey::Inbound(incoming);
    let outbound = AttemptKey::Outbound(outgoing, address.clone());
    let inbound_permit = budget.reserve(inbound.clone(), None).unwrap();
    assert_connection_budget_err(
        &budget.reserve(AttemptKey::Inbound(other), None),
        "budget.reserve(AttemptKey::Inbound(other), None)",
    );
    let outbound_permit = budget.reserve(outbound.clone(), Some(peer)).unwrap();
    assert_connection_budget_err(
        &budget.reserve(AttemptKey::Outbound(other, address), None),
        "budget .reserve(AttemptKey::Outbound(other, address), None)",
    );
    assert_eq!(occupancy(&budget, peer), (2, [1, 1], 1));

    assert_connection_budget_err(
        &budget.authorize_inbound(incoming, peer),
        "budget.authorize_inbound(incoming, peer)",
    );
    assert_eq!(occupancy(&budget, peer), (2, [1, 1], 1));
    drop(outbound_permit);
    assert_eq!(occupancy(&budget, peer), (1, [1, 0], 0));
    let admission = budget.authorize_inbound(incoming, peer).unwrap();
    assert_eq!(occupancy(&budget, peer), (1, [1, 0], 1));
    admission.establish().unwrap();
    assert_eq!(occupancy(&budget, peer), (1, [0, 0], 1));
    assert_connection_budget_err(
        &budget.reserve(outbound.clone(), Some(peer)),
        "budget.reserve(outbound.clone(), Some(peer))",
    );

    let other_peer = Keypair::generate_ed25519().public().to_peer_id();
    let other_inbound = budget.reserve(AttemptKey::Inbound(other), None).unwrap();
    budget
        .authorize_inbound(other, other_peer)
        .unwrap()
        .establish()
        .unwrap();
    let last_outbound = budget.reserve(outbound, None).unwrap();
    assert_eq!(occupancy(&budget, peer), (3, [0, 1], 1));
    // The pending and inbound caps still have room, but the overall cap is full.
    assert_connection_budget_err(
        &budget.reserve(replacement.clone(), None),
        "budget.reserve(replacement.clone(), None)",
    );
    drop(inbound_permit);
    let replacement = budget.reserve(replacement, None).unwrap();
    assert_eq!(occupancy(&budget, peer), (3, [1, 1], 0));
    drop((replacement, last_outbound, other_inbound));
    assert_eq!(occupancy(&budget, peer), (0, [0, 0], 0));
}

#[path = "connection_budget_authentication_tests.rs"]
mod authentication_tests;

fn swarm(key: &Keypair, budget: Option<ConnectionBudget>) -> Swarm<Behaviour> {
    build_swarm_with_receiver(
        key,
        false,
        false,
        Duration::from_secs(3),
        init_shared_wire_byte_counters(),
        PeerRecordReceiver::legacy(),
        budget,
    )
}

async fn listen(
    swarm: &mut Swarm<impl libp2p::swarm::NetworkBehaviour>,
    address: &str,
) -> Multiaddr {
    swarm.listen_on(address.parse().unwrap()).unwrap();
    loop {
        if let SwarmEvent::NewListenAddr { address, .. } = swarm.select_next_some().await {
            return address;
        }
    }
}

async fn budgeted_event(
    budgeted: &mut Swarm<Behaviour>,
    remote: &mut Swarm<Behaviour>,
) -> SwarmEvent<BehaviourEvent> {
    loop {
        if let Either::Left((event, _)) =
            select(budgeted.select_next_some(), remote.select_next_some()).await
        {
            return event;
        }
    }
}

#[test]
fn assembled_quic_swarm_shares_peer_occupancy_between_inbound_and_outbound() {
    exercise_direct_transport("/ip4/127.0.0.1/udp/0/quic-v1");
}

#[test]
fn assembled_tcp_swarm_shares_peer_occupancy_between_inbound_and_outbound() {
    exercise_direct_transport("/ip4/127.0.0.1/tcp/0");
}

fn exercise_direct_transport(bind: &str) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(12), async {
                let budget = ConnectionBudget::new(limits()).unwrap();
                let mut budgeted = swarm(&Keypair::generate_ed25519(), Some(budget.clone()));
                let mut remote = swarm(&Keypair::generate_ed25519(), None);
                let local_peer = *budgeted.local_peer_id();
                let remote_peer = *remote.local_peer_id();
                let local_address = listen(&mut budgeted, bind).await;
                let remote_address = listen(&mut remote, bind).await;
                remote.dial(dial_for(local_peer, local_address.clone())).unwrap();

                let first_incoming = loop {
                    if let SwarmEvent::IncomingConnection { connection_id, .. } =
                        budgeted_event(&mut budgeted, &mut remote).await
                    {
                        break connection_id;
                    }
                };
                assert_eq!(occupancy(&budget, remote_peer), (1, [1, 0], 0));
                loop {
                    match budgeted_event(&mut budgeted, &mut remote).await {
                        SwarmEvent::ConnectionEstablished { connection_id, peer_id, .. } => {
                            assert_eq!(connection_id, first_incoming);
                            assert_eq!(peer_id, remote_peer);
                            break;
                        }
                        SwarmEvent::IncomingConnectionError { error, .. } => {
                            panic!("first admissible peer failed: {error}");
                        }
                        _ => {}
                    }
                }
                assert_eq!(occupancy(&budget, remote_peer), (1, [0, 0], 1));

                remote.dial(dial_for(local_peer, local_address)).unwrap();
                loop {
                    match budgeted_event(&mut budgeted, &mut remote).await {
                        SwarmEvent::IncomingConnection { .. } => {
                            assert_eq!(occupancy(&budget, remote_peer), (2, [1, 0], 1));
                        }
                        SwarmEvent::IncomingConnectionError {
                            peer_id: Some(peer),
                            error: ListenError::Denied { .. },
                            ..
                        } => {
                            assert_eq!(peer, remote_peer);
                            break;
                        }
                        SwarmEvent::ConnectionEstablished { .. } => {
                            panic!("authenticated peer exceeded its shared bucket");
                        }
                        _ => {}
                    }
                }
                // Swarm has reported denial but the rejected muxer still needs teardown.
                assert_eq!(occupancy(&budget, remote_peer), (2, [1, 0], 1));
                while occupancy(&budget, remote_peer).0 == 2 {
                    let _ = tokio::time::timeout(
                        Duration::from_millis(10),
                        budgeted_event(&mut budgeted, &mut remote),
                    )
                    .await;
                }
                assert_eq!(occupancy(&budget, remote_peer), (1, [0, 0], 1));
                assert!(matches!(
                    budgeted.dial(dial_for(remote_peer, remote_address.clone())),
                    Err(DialError::Denied { .. })
                ));
                assert_eq!(occupancy(&budget, remote_peer), (1, [0, 0], 1));

                // An unqualified address holds the outbound slot without a peer
                // charge until real authentication identifies the already occupied peer.
                let unknown = DialOpts::unknown_peer_id()
                    .address(remote_address.clone())
                    .allocate_new_port()
                    .build();
                let unknown_id = unknown.connection_id();
                budgeted.dial(unknown).unwrap();
                assert_eq!(occupancy(&budget, remote_peer), (2, [0, 1], 1));
                loop {
                    match budgeted_event(&mut budgeted, &mut remote).await {
                        SwarmEvent::OutgoingConnectionError {
                            connection_id,
                            peer_id,
                            error: DialError::Denied { .. },
                        } if connection_id == unknown_id => {
                            assert_eq!(peer_id, Some(remote_peer));
                            assert_eq!(budget.0.diagnostics.latest().0, Some(ResourceBudgetRejection::PerPeer));
                            break;
                        }
                        SwarmEvent::ConnectionEstablished { connection_id, .. }
                            if connection_id == unknown_id => panic!("unknown dial bypassed per-peer cap"),
                        _ => {}
                    }
                }
                while occupancy(&budget, remote_peer).0 == 2 {
                    let _ = tokio::time::timeout(
                        Duration::from_millis(10),
                        budgeted_event(&mut budgeted, &mut remote),
                    )
                    .await;
                }

                assert!(budgeted.close_connection(first_incoming));
                assert_eq!(occupancy(&budget, remote_peer), (1, [0, 0], 1));
                while !matches!(
                    budgeted_event(&mut budgeted, &mut remote).await,
                    SwarmEvent::ConnectionClosed { connection_id, .. } if connection_id == first_incoming
                ) {}
                assert_eq!(occupancy(&budget, remote_peer), (0, [0, 0], 0));

                let outbound = dial_for(remote_peer, remote_address);
                let outgoing_id = outbound.connection_id();
                budgeted.dial(outbound).unwrap();
                assert_eq!(occupancy(&budget, remote_peer), (1, [0, 1], 1));
                loop {
                    match budgeted_event(&mut budgeted, &mut remote).await {
                        SwarmEvent::ConnectionEstablished { connection_id, peer_id, .. } => {
                            assert_eq!(connection_id, outgoing_id);
                            assert_eq!(peer_id, remote_peer);
                            break;
                        }
                        SwarmEvent::OutgoingConnectionError { error, .. } => {
                            panic!("outbound did not recover after close: {error}");
                        }
                        _ => {}
                    }
                }
                assert_eq!(occupancy(&budget, remote_peer), (1, [0, 0], 1));
            }).await.expect("connection budget probe timed out");
        });
}

#[test]
fn real_multiaddress_quic_dial_shares_one_peer_admission_slot() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(8), async {
                let budget = ConnectionBudget::new(limits()).unwrap();
                let mut source = swarm(&Keypair::generate_ed25519(), Some(budget.clone()));
                let mut remote = swarm(&Keypair::generate_ed25519(), None);
                let peer = *remote.local_peer_id();
                let bind = "/ip4/127.0.0.1/udp/0/quic-v1";
                let first = listen(&mut remote, bind).await.with_p2p(peer).unwrap();
                let second = listen(&mut remote, bind).await.with_p2p(peer).unwrap();
                assert_ne!(first, second);
                assert_eq!(budget.0.diagnostics.latest().0, None);
                let opts = DialOpts::peer_id(peer)
                    .addresses(vec![first.clone(), second])
                    .build();
                let expected = opts.connection_id();
                source.dial(opts).unwrap();
                assert_eq!(occupancy(&budget, peer), (1, [0, 1], 1));
                assert_eq!(
                    budget.0.diagnostics.latest().0,
                    Some(ResourceBudgetRejection::PerPeer)
                );
                loop {
                    match budgeted_event(&mut source, &mut remote).await {
                        SwarmEvent::ConnectionEstablished {
                            connection_id,
                            endpoint,
                            ..
                        } if connection_id == expected => {
                            assert_eq!(endpoint.get_remote_address(), &first);
                            assert_eq!(occupancy(&budget, peer), (1, [0, 0], 1));
                            break;
                        }
                        SwarmEvent::OutgoingConnectionError {
                            connection_id,
                            error,
                            ..
                        } if connection_id == expected => {
                            panic!("first admissible QUIC address failed: {error}");
                        }
                        _ => {}
                    }
                }
            })
            .await
            .expect("real QUIC multi-address dial did not establish");
        });
}

#[path = "connection_budget_pending_tests.rs"]
mod pending_tests;

#[path = "connection_budget_relay_io_tests.rs"]
mod relay_io;

#[test]
fn assembled_relay_circuit_uses_shared_connection_budget_and_recovers_after_close() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(12), exercise_relay_circuit())
                .await
                .expect("relay circuit budget probe timed out");
        });
}

async fn exercise_relay_circuit() {
    let relay_key = Keypair::generate_ed25519();
    let relay_peer = relay_key.public().to_peer_id();
    let transport = libp2p::tcp::tokio::Transport::new(libp2p::tcp::Config::default())
        .upgrade(libp2p::core::upgrade::Version::V1)
        .authenticate(libp2p::noise::Config::new(&relay_key).unwrap())
        .multiplex(libp2p::yamux::Config::default())
        .boxed();
    let mut server = Swarm::new(
        transport,
        relay::Behaviour::new(relay_peer, relay::Config::default()),
        relay_peer,
        Config::with_tokio_executor().with_idle_connection_timeout(Duration::from_secs(12)),
    );
    let relay_address = listen(&mut server, "/ip4/127.0.0.1/tcp/0").await;
    server.add_external_address(relay_address.clone());
    let relay_task = tokio::spawn(async move { while server.next().await.is_some() {} });

    let source_budget = ConnectionBudget::new(limits()).unwrap();
    let destination_budget = ConnectionBudget::new(limits()).unwrap();
    let (mut source, source_bytes) =
        relay_io::swarm_with_byte_window(&Keypair::generate_ed25519(), source_budget.clone());
    let (mut destination, destination_bytes) =
        relay_io::swarm_with_byte_window(&Keypair::generate_ed25519(), destination_budget.clone());
    relay_io::seed_direct_candidate(&mut source).await;
    relay_io::seed_direct_candidate(&mut destination).await;
    let source_peer = *source.local_peer_id();
    let destination_peer = *destination.local_peer_id();
    let listener = destination
        .listen_on(
            relay_address
                .clone()
                .with(Protocol::P2p(relay_peer))
                .with(Protocol::P2pCircuit),
        )
        .unwrap();
    let circuit_address = loop {
        match destination.select_next_some().await {
            SwarmEvent::NewListenAddr {
                address,
                listener_id,
            } if listener_id == listener => {
                assert!(
                    address
                        .iter()
                        .any(|component| component == Protocol::P2pCircuit)
                );
                break address;
            }
            SwarmEvent::ListenerClosed {
                listener_id,
                reason,
                ..
            } if listener_id == listener => {
                panic!("relay reservation terminated: {reason:?}");
            }
            _ => {}
        }
    };
    assert_eq!(occupancy(&destination_budget, relay_peer), (1, [0, 0], 1));
    source.dial(dial_for(relay_peer, relay_address)).unwrap();
    loop {
        match budgeted_event(&mut source, &mut destination).await {
            SwarmEvent::ConnectionEstablished {
                peer_id, endpoint, ..
            } => {
                assert_eq!(peer_id, relay_peer);
                assert!(!endpoint.is_relayed());
                break;
            }
            SwarmEvent::OutgoingConnectionError { error, .. } => {
                panic!("relay carrier failed: {error}")
            }
            _ => {}
        }
    }

    let first = dial_relay_circuit(
        &mut source,
        &mut destination,
        &source_budget,
        &destination_budget,
        circuit_address.clone(),
    )
    .await;
    relay_io::observe_dcutr_budget_refusal(
        &mut source,
        &mut destination,
        &source_budget,
        &destination_budget,
    )
    .await;
    relay_io::verify_nested_request(
        &mut source,
        &mut destination,
        &source_bytes,
        &destination_bytes,
    )
    .await;
    assert!(matches!(
        source.dial(dial_for(destination_peer, circuit_address.clone())),
        Err(DialError::Denied { .. })
    ));
    assert_eq!(occupancy(&source_budget, destination_peer), (2, [0, 0], 1));

    assert!(source.close_connection(first));
    assert_eq!(occupancy(&source_budget, destination_peer), (2, [0, 0], 1));
    let (mut source_closed, mut destination_closed) = (false, false);
    while !(source_closed && destination_closed) {
        match select(source.select_next_some(), destination.select_next_some()).await {
            Either::Left((SwarmEvent::ConnectionClosed { connection_id, .. }, _))
                if connection_id == first =>
            {
                source_closed = true
            }
            Either::Right((
                SwarmEvent::ConnectionClosed {
                    peer_id, endpoint, ..
                },
                _,
            )) if peer_id == source_peer && endpoint.is_relayed() => destination_closed = true,
            _ => {}
        }
    }
    assert_eq!(occupancy(&source_budget, destination_peer), (1, [0, 0], 0));
    assert_eq!(occupancy(&destination_budget, source_peer), (1, [0, 0], 0));
    assert_eq!(occupancy(&source_budget, relay_peer), (1, [0, 0], 1));
    assert_eq!(occupancy(&destination_budget, relay_peer), (1, [0, 0], 1));

    dial_relay_circuit(
        &mut source,
        &mut destination,
        &source_budget,
        &destination_budget,
        circuit_address,
    )
    .await;
    relay_task.abort();
}

async fn dial_relay_circuit(
    source: &mut Swarm<Behaviour>,
    destination: &mut Swarm<Behaviour>,
    source_budget: &ConnectionBudget,
    destination_budget: &ConnectionBudget,
    address: Multiaddr,
) -> ConnectionId {
    let source_peer = *source.local_peer_id();
    let destination_peer = *destination.local_peer_id();
    let address = address.with_p2p(destination_peer).unwrap();
    let opts = dial_for(destination_peer, address.clone());
    let connection = opts.connection_id();
    source.dial(opts).unwrap();
    assert_eq!(occupancy(source_budget, destination_peer), (2, [0, 1], 1));
    let mut incoming = None;
    let (mut outbound, mut inbound) = (false, false);
    while !(outbound && inbound) {
        match select(source.select_next_some(), destination.select_next_some()).await {
            Either::Left((
                SwarmEvent::ConnectionEstablished {
                    connection_id,
                    peer_id,
                    endpoint,
                    ..
                },
                _,
            )) if connection_id == connection => {
                assert_eq!(peer_id, destination_peer);
                assert!(endpoint.is_relayed());
                assert_eq!(endpoint.get_remote_address(), &address);
                outbound = true;
            }
            Either::Left((
                SwarmEvent::OutgoingConnectionError {
                    connection_id,
                    error,
                    ..
                },
                _,
            )) if connection_id == connection => panic!("outbound relay circuit failed: {error}"),
            Either::Right((
                SwarmEvent::IncomingConnection {
                    connection_id,
                    local_addr,
                    ..
                },
                _,
            )) if local_addr
                .iter()
                .any(|component| component == Protocol::P2pCircuit) =>
            {
                assert!(incoming.replace(connection_id).is_none());
                assert_eq!(occupancy(destination_budget, source_peer), (2, [1, 0], 0));
            }
            Either::Right((
                SwarmEvent::ConnectionEstablished {
                    connection_id,
                    peer_id,
                    endpoint,
                    ..
                },
                _,
            )) if peer_id == source_peer => {
                assert!(endpoint.is_relayed());
                assert_eq!(Some(connection_id), incoming);
                inbound = true;
            }
            Either::Right((SwarmEvent::IncomingConnectionError { error, .. }, _)) => {
                panic!("inbound relay circuit failed: {error}")
            }
            _ => {}
        }
    }
    assert_eq!(occupancy(source_budget, destination_peer), (2, [0, 0], 1));
    assert_eq!(occupancy(destination_budget, source_peer), (2, [0, 0], 1));
    connection
}

fn assert_connection_budget_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}

#[path = "connection_budget_window_and_deadline_tests.rs"]
mod connection_budget_window_and_deadline_tests;
