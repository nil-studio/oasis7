use super::*;

#[test]
fn peer_record_transport_paths_rank_direct_before_hole_punch_before_relay() {
    let keypair = Keypair::generate_ed25519();
    let signed = signed_test_peer_record(
        &keypair,
        PeerId::from(keypair.public()),
        &[
            "/ip4/127.0.0.1/tcp/4102",
            "/ip4/127.0.0.1/udp/4103/quic-v1",
            "/ip4/127.0.0.1/tcp/4102",
        ],
        &["/ip4/127.0.0.1/udp/5103/quic-v1"],
        &["/dns4/relay.example/tcp/443/p2p-circuit"],
        77,
    );

    let paths = peer_record_transport_paths(&signed).expect("transport paths");
    assert_eq!(paths.len(), 4);
    assert_eq!(paths[0].kind, TransportPathKind::Direct);
    assert_eq!(paths[0].flavor, TransportSessionFlavor::Quic);
    assert_eq!(paths[0].security, TransportSecurity::QuicTls);
    assert_eq!(paths[0].muxer, TransportMuxer::Quic);
    assert_eq!(paths[1].kind, TransportPathKind::Direct);
    assert_eq!(paths[1].flavor, TransportSessionFlavor::TcpNoiseYamux);
    assert_eq!(paths[1].security, TransportSecurity::Noise);
    assert_eq!(paths[1].muxer, TransportMuxer::Yamux);
    assert_eq!(paths[2].kind, TransportPathKind::HolePunched);
    assert_eq!(paths[2].flavor, TransportSessionFlavor::Quic);
    assert_eq!(paths[3].kind, TransportPathKind::RelayReserved);
    assert_eq!(paths[3].flavor, TransportSessionFlavor::RelayTunnel);
    assert!(paths[0].addr.to_string().contains("/p2p/"));
}

#[test]
fn preferred_transport_path_skips_direct_and_falls_back_to_hole_punch_before_relay() {
    let keypair = Keypair::generate_ed25519();
    let signed = signed_test_peer_record(
        &keypair,
        PeerId::from(keypair.public()),
        &["/ip4/127.0.0.1/udp/4103/quic-v1", "/ip4/127.0.0.1/tcp/4102"],
        &["/ip4/127.0.0.1/udp/5103/quic-v1"],
        &["/dns4/relay.example/tcp/443/p2p-circuit"],
        77,
    );

    let paths = peer_record_transport_paths(&signed).expect("transport paths");
    let failed: HashSet<String> = [paths[0].label(), paths[1].label()].into_iter().collect();
    let selected =
        select_preferred_transport_path(paths.as_slice(), &failed).expect("fallback path");
    assert_eq!(selected.kind, TransportPathKind::HolePunched);
    assert_eq!(selected.flavor, TransportSessionFlavor::Quic);
}

#[test]
fn sync_known_transport_paths_removes_stale_failed_labels() {
    let keypair = Keypair::generate_ed25519();
    let peer_id = PeerId::from(keypair.public());
    let signed = signed_test_peer_record(
        &keypair,
        peer_id,
        &["/ip4/127.0.0.1/udp/4103/quic-v1", "/ip4/127.0.0.1/tcp/4102"],
        &["/ip4/127.0.0.1/udp/5103/quic-v1"],
        &["/dns4/relay.example/tcp/443/p2p-circuit"],
        77,
    );
    let initial_paths = peer_record_transport_paths(&signed).expect("transport paths");

    let mut known = HashMap::new();
    let mut failed: HashSet<String> = [initial_paths[3].label()].into_iter().collect();
    sync_known_transport_paths(&mut known, &mut failed, peer_id, initial_paths.clone());
    sync_known_transport_paths(
        &mut known,
        &mut failed,
        peer_id,
        initial_paths[..3].to_vec(),
    );
    assert!(failed.is_empty());
}

#[test]
fn active_transport_path_from_endpoint_infers_quic_and_relay_semantics() {
    let peer_id = PeerId::random();

    let quic_path = active_transport_path_from_endpoint(
        &HashMap::new(),
        peer_id,
        &"/ip4/127.0.0.1/udp/4103/quic-v1"
            .parse()
            .expect("quic endpoint"),
    );
    assert_eq!(quic_path.kind, TransportPathKind::Direct);
    assert_eq!(quic_path.flavor, TransportSessionFlavor::Quic);
    assert_eq!(quic_path.security, TransportSecurity::QuicTls);
    assert_eq!(quic_path.muxer, TransportMuxer::Quic);

    let relay_path = active_transport_path_from_endpoint(
        &HashMap::new(),
        peer_id,
        &format!(
            "/dns4/relay.example/tcp/443/p2p/{}/p2p-circuit",
            PeerId::random()
        )
        .parse()
        .expect("relay endpoint"),
    );
    assert_eq!(relay_path.kind, TransportPathKind::RelayReserved);
    assert_eq!(relay_path.flavor, TransportSessionFlavor::RelayTunnel);
    assert_eq!(relay_path.security, TransportSecurity::Noise);
    assert_eq!(relay_path.muxer, TransportMuxer::Yamux);
}

#[test]
fn active_transport_path_from_endpoint_keeps_hole_punch_kind_when_known() {
    let peer_id = PeerId::random();
    let signed = signed_test_peer_record(
        &Keypair::generate_ed25519(),
        peer_id,
        &[],
        &["/ip4/127.0.0.1/udp/5103/quic-v1"],
        &[],
        77,
    );
    let mut known = HashMap::new();
    known.insert(
        peer_id,
        peer_record_transport_paths(&signed).expect("transport paths"),
    );
    let hole_punched_path = active_transport_path_from_endpoint(
        &known,
        peer_id,
        &"/ip4/127.0.0.1/udp/5103/quic-v1"
            .parse()
            .expect("hole-punch endpoint"),
    );
    assert_eq!(hole_punched_path.kind, TransportPathKind::HolePunched);
    assert_eq!(hole_punched_path.flavor, TransportSessionFlavor::Quic);
}

#[test]
fn active_transport_path_from_endpoint_keeps_unsigned_ephemeral_tcp_port_distinct() {
    let peer_id = PeerId::random();
    let signed = signed_test_peer_record(
        &Keypair::generate_ed25519(),
        peer_id,
        &["/ip4/39.104.205.67/tcp/5612"],
        &[],
        &[],
        77,
    );
    let mut known = HashMap::new();
    known.insert(
        peer_id,
        peer_record_transport_paths(&signed).expect("transport paths"),
    );

    let mapped_path = active_transport_path_from_endpoint(
        &known,
        peer_id,
        &format!("/ip4/39.104.205.67/tcp/60900/p2p/{peer_id}")
            .parse()
            .expect("listener endpoint"),
    );

    assert_eq!(
        mapped_path.addr.to_string(),
        format!("/ip4/39.104.205.67/tcp/60900/p2p/{peer_id}")
    );
    assert_eq!(mapped_path.kind, TransportPathKind::Direct);
    assert_eq!(mapped_path.flavor, TransportSessionFlavor::TcpNoiseYamux);
    // The authenticated connection does not authenticate the different signed
    // listener port, so no original-record lease may be inherited.
    assert!(mapped_path.record_lease.is_none());
}
