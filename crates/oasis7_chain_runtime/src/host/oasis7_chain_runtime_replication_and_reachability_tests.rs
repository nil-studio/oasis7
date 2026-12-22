#![cfg_attr(not(feature = "test_tier_full"), allow(dead_code, unused_imports))]
use super::*;

#[cfg(feature = "test_tier_full")]
#[test]
fn default_runtime_paths_depend_on_node_id() {
    let options = CliOptions {
        node_id: "node-z".to_string(),
        ..CliOptions::default()
    };
    let paths = super::super::resolve_runtime_paths(&options);
    assert!(
        paths
            .execution_world_dir
            .to_string_lossy()
            .contains("output/chain-runtime/node-z")
    );
    assert!(
        paths
            .runtime_root
            .to_string_lossy()
            .contains("output/chain-runtime/node-z")
    );
    assert!(
        paths
            .replication_root
            .to_string_lossy()
            .contains("output/node-distfs/node-z")
    );
}

#[cfg(feature = "test_tier_full")]
#[test]
fn custom_runtime_root_overrides_default_runtime_paths() {
    let options = CliOptions {
        node_id: "node-z".to_string(),
        runtime_root: Some("custom/runtime".into()),
        ..CliOptions::default()
    };
    let paths = super::super::resolve_runtime_paths(&options);
    assert_eq!(paths.runtime_root, Path::new("custom/runtime"));
    assert_eq!(
        paths.reward_runtime_report_dir,
        Path::new("custom/runtime").join("reward-runtime-report")
    );
    assert_eq!(
        paths.reward_runtime_state_path,
        Path::new("custom/runtime").join("reward-runtime-state.json")
    );
}

#[cfg(feature = "test_tier_full")]
#[test]
fn custom_replication_root_overrides_default_runtime_path() {
    let options = CliOptions {
        node_id: "node-z".to_string(),
        replication_root: Some("custom/replication".into()),
        ..CliOptions::default()
    };
    let paths = super::super::resolve_runtime_paths(&options);
    assert_eq!(paths.replication_root, Path::new("custom/replication"));
}

#[cfg(feature = "test_tier_full")]
#[test]
fn default_replication_network_config_uses_loopback_ephemeral_listen() {
    let signing_key = SigningKey::from_bytes(&[9_u8; 32]);
    let keypair = node_keypair_config::NodeKeypairConfig {
        private_key_hex: hex::encode(signing_key.to_bytes()),
        public_key_hex: hex::encode(signing_key.verifying_key().to_bytes()),
    };
    let options = CliOptions::default();
    let paths = super::super::resolve_runtime_paths(&options);
    let config = build_default_replication_network_config(&options, &keypair, &paths)
        .expect("default replication network config should build");
    assert_eq!(config.listen_addrs.len(), 1);
    assert_eq!(
        config.listen_addrs[0].to_string(),
        DEFAULT_REPLICATION_NETWORK_LISTEN
    );
    assert!(config.bootstrap_peers.is_empty());
    assert!(config.enable_autonat);
    assert!(!config.allow_local_handler_fallback_when_no_peers);
    assert_eq!(config.bootstrap_redial_interval_ms, 1_000);
    assert_eq!(config.discovery_query_interval_ms, 15_000);
    assert_eq!(config.republish_interval_ms, 5 * 60 * 1000);
    assert!(config.keypair.is_some());
    let peer_record = config.peer_record.expect("peer record");
    assert_eq!(peer_record.node_id, DEFAULT_NODE_ID);
    assert_eq!(peer_record.node_role, "validator_core");
    assert_eq!(peer_record.deployment_mode, PeerDeploymentMode::Private);
    assert_eq!(
        peer_record.reachability_class,
        PeerReachabilityClass::Private
    );
    assert_eq!(
        peer_record.discovery_sources,
        vec![
            PeerDiscoverySource::StaticBootstrap,
            PeerDiscoverySource::Dht
        ]
    );
}

#[cfg(feature = "test_tier_full")]
#[test]
fn default_replication_network_config_uses_explicit_topology_addrs() {
    let signing_key = SigningKey::from_bytes(&[10_u8; 32]);
    let keypair = node_keypair_config::NodeKeypairConfig {
        private_key_hex: hex::encode(signing_key.to_bytes()),
        public_key_hex: hex::encode(signing_key.verifying_key().to_bytes()),
    };
    let options = parse_options(
        [
            "--replication-network-listen",
            "/ip4/127.0.0.1/tcp/19741",
            "--replication-network-peer",
            "/ip4/127.0.0.1/tcp/19742",
            "--replication-network-peer",
            "/ip4/127.0.0.1/tcp/19743",
        ]
        .into_iter(),
    )
    .expect("parse should succeed");
    let paths = super::super::resolve_runtime_paths(&options);
    let config = build_default_replication_network_config(&options, &keypair, &paths)
        .expect("explicit replication network config should build");

    assert_eq!(
        config
            .listen_addrs
            .iter()
            .map(|addr| addr.to_string())
            .collect::<Vec<_>>(),
        vec!["/ip4/127.0.0.1/tcp/19741".to_string()]
    );
    assert_eq!(
        config
            .bootstrap_peers
            .iter()
            .map(|addr| addr.to_string())
            .collect::<Vec<_>>(),
        vec![
            "/ip4/127.0.0.1/tcp/19742".to_string(),
            "/ip4/127.0.0.1/tcp/19743".to_string(),
        ]
    );
}

#[cfg(feature = "test_tier_full")]
#[test]
fn triad_low_traffic_replication_network_config_slows_control_plane_churn() {
    let signing_key = SigningKey::from_bytes(&[12_u8; 32]);
    let keypair = node_keypair_config::NodeKeypairConfig {
        private_key_hex: hex::encode(signing_key.to_bytes()),
        public_key_hex: hex::encode(signing_key.verifying_key().to_bytes()),
    };
    let options = parse_options(
        [
            "--traffic-profile",
            "triad_low_traffic",
            "--replication-network-peer",
            "/ip4/39.104.204.172/tcp/5611",
            "--replication-network-peer",
            "/ip4/39.104.205.67/tcp/5612",
        ]
        .into_iter(),
    )
    .expect("parse should succeed");
    let paths = super::super::resolve_runtime_paths(&options);
    let config = build_default_replication_network_config(&options, &keypair, &paths)
        .expect("low-traffic replication network config should build");

    assert_eq!(config.bootstrap_redial_interval_ms, 10_000);
    assert_eq!(config.discovery_query_interval_ms, 180_000);
    assert_eq!(config.republish_interval_ms, 30 * 60 * 1000);
    assert!(!config.enable_autonat);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn replication_network_config_applies_ipv4_subnet_active_peer_limit() {
    let signing_key = SigningKey::from_bytes(&[13_u8; 32]);
    let keypair = node_keypair_config::NodeKeypairConfig {
        private_key_hex: hex::encode(signing_key.to_bytes()),
        public_key_hex: hex::encode(signing_key.verifying_key().to_bytes()),
    };
    let options = parse_options(
        [
            "--p2p-max-ipv4-subnet-active-peers",
            "3",
            "--replication-network-peer",
            "/ip4/39.104.204.172/tcp/5611",
        ]
        .into_iter(),
    )
    .expect("parse should succeed");
    let paths = super::super::resolve_runtime_paths(&options);
    let config = build_default_replication_network_config(&options, &keypair, &paths)
        .expect("replication network config should build");

    assert_eq!(
        config.peer_manager_policy.max_ipv4_subnet_active_peers,
        Some(3)
    );
}

#[cfg(feature = "test_tier_full")]
#[test]
fn triad_low_traffic_node_profile_reduces_gossip_and_feedback_budgets() {
    let options = parse_options(
        [
            "--node-role",
            "storage",
            "--traffic-profile",
            "triad_low_traffic",
        ]
        .into_iter(),
    )
    .expect("parse should succeed");
    let base = NodeConfig::new("node-a", "world-a", NodeRole::Storage)
        .expect("base node config should build");
    let config = apply_traffic_profile_to_node_config(base, &options)
        .expect("profile application should succeed");

    assert_eq!(config.max_dynamic_gossip_peers, 8);
    assert_eq!(config.dynamic_gossip_peer_ttl_ms, 60 * 60 * 1000);
    let feedback = config
        .feedback_p2p
        .expect("storage role should keep feedback p2p");
    assert_eq!(feedback.max_incoming_announces_per_tick, 8);
    assert_eq!(feedback.max_outgoing_announces_per_tick, 8);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn build_default_peer_record_tracks_runtime_identity_boundary() {
    let options = CliOptions {
        node_id: "node-p2p".to_string(),
        world_id: "world-p2p".to_string(),
        node_role: NodeRole::Storage,
        p2p_node_role: PeerNodeRole::FullStorage,
        ..CliOptions::default()
    };
    let record = build_default_peer_record(&options);
    assert!(record.peer_id.is_empty());
    assert_eq!(record.node_id, "node-p2p");
    assert_eq!(record.world_id, "world-p2p");
    assert_eq!(record.network_id, "world-p2p");
    assert_eq!(record.node_role, "full_storage");
    assert_eq!(record.deployment_mode, PeerDeploymentMode::Private);
    assert_eq!(record.reachability_class, PeerReachabilityClass::Private);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn parse_options_reads_explicit_p2p_policy_overrides() {
    let options = parse_options(
        [
            "--node-role",
            "observer",
            "--p2p-deployment-mode",
            "public",
            "--p2p-node-role",
            "relay",
        ]
        .into_iter(),
    )
    .expect("parse should succeed");
    assert_eq!(options.node_role, NodeRole::Observer);
    assert_eq!(options.p2p_deployment_mode, PeerDeploymentMode::Public);
    assert_eq!(options.p2p_node_role, PeerNodeRole::Relay);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn parse_options_reads_user_mode_detection_hints() {
    let options = parse_options(
        [
            "--node-role",
            "storage",
            "--p2p-user-mode",
            "auto_join",
            "--p2p-accept-public-entry",
            "--p2p-detected-reachability",
            "public",
            "--p2p-detected-hole-punch",
            "viable",
            "--p2p-detected-probe-unstable",
            "--p2p-detected-relay-unavailable",
        ]
        .into_iter(),
    )
    .expect("parse should succeed");

    assert_eq!(options.p2p_user_mode, NodeUserMode::AutoJoin);
    assert!(options.p2p_accept_public_entry);
    assert_eq!(
        options.p2p_detected_reachability,
        Some(PeerReachabilityClass::Public)
    );
    assert_eq!(
        options.p2p_detected_hole_punch_viability,
        NodeHolePunchViability::Viable
    );
    assert!(!options.p2p_detected_probe_stable);
    assert!(!options.p2p_detected_relay_available);
    assert!(options.p2p_detected_reachability_explicit);
    assert!(options.p2p_detected_hole_punch_viability_explicit);
    assert!(options.p2p_detected_relay_available_explicit);
    assert!(options.p2p_detected_probe_stable_explicit);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn live_reachability_snapshot_upgrades_detection_when_cli_hints_are_absent() {
    let options = parse_options(["--node-role", "observer"].into_iter()).expect("parse");
    let (recommendation, detection) = build_live_node_network_policy_recommendation(
        &options,
        Some(&Libp2pReachabilitySnapshot {
            active_transport_kind: Some(LiveTransportKind::HolePunched),
            active_direct_path_count: 0,
            active_hole_punch_path_count: 1,
            active_relay_path_count: 0,
            relay_reservation_active: false,
            hole_punch_state: LiveHolePunchState::Viable,
            ..Libp2pReachabilitySnapshot::default()
        }),
    )
    .expect("recommendation");

    assert_eq!(
        detection.observed_reachability,
        Some(PeerReachabilityClass::Hybrid)
    );
    assert_eq!(
        detection.hole_punch_viability,
        NodeHolePunchViability::Viable
    );
    assert!(!detection.relay_available);
    assert!(detection.probe_stable);
    assert_eq!(
        recommendation.recommended_user_mode,
        NodeUserMode::PublicEntry
    );
    assert_eq!(
        recommendation.effective_user_mode,
        NodeUserMode::PrivateSafe
    );
}

#[cfg(feature = "test_tier_full")]
#[test]
fn idle_reachability_snapshots_do_not_claim_relay_only_or_blocked_hole_punch() {
    let options = parse_options(["--node-role", "observer"].into_iter()).expect("parse");
    for relay_reservation_active in [true, false] {
        let (_, detection) = build_live_node_network_policy_recommendation(
            &options,
            Some(&Libp2pReachabilitySnapshot {
                active_transport_kind: None,
                active_direct_path_count: 0,
                active_hole_punch_path_count: 0,
                active_relay_path_count: 0,
                relay_reservation_active,
                hole_punch_state: LiveHolePunchState::Unknown,
                ..Libp2pReachabilitySnapshot::default()
            }),
        )
        .expect("recommendation");

        assert_eq!(detection.observed_reachability, None);
        assert_eq!(detection.relay_available, relay_reservation_active);
        assert_eq!(detection.probe_stable, relay_reservation_active);
        assert_eq!(
            detection.hole_punch_viability,
            NodeHolePunchViability::Unknown
        );
    }
}

#[cfg(feature = "test_tier_full")]
#[test]
fn direct_and_relay_active_paths_do_not_auto_promote_to_public_entry() {
    let options = parse_options(["--node-role", "observer"].into_iter()).expect("parse");
    let (recommendation, detection) = build_live_node_network_policy_recommendation(
        &options,
        Some(&Libp2pReachabilitySnapshot {
            active_transport_kind: Some(LiveTransportKind::RelayReserved),
            active_direct_path_count: 1,
            active_hole_punch_path_count: 0,
            active_relay_path_count: 1,
            relay_reservation_active: true,
            hole_punch_state: LiveHolePunchState::Unknown,
            ..Libp2pReachabilitySnapshot::default()
        }),
    )
    .expect("recommendation");

    assert_eq!(
        detection.observed_reachability,
        Some(PeerReachabilityClass::RelayOnly)
    );
    assert_eq!(
        recommendation.recommended_user_mode,
        NodeUserMode::PrivateSafe
    );
    assert_eq!(
        recommendation.effective_user_mode,
        NodeUserMode::PrivateSafe
    );
    assert!(detection.relay_available);
    assert!(detection.probe_stable);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn explicit_cli_detection_hints_override_live_snapshot() {
    let options = parse_options(
        [
            "--node-role",
            "observer",
            "--p2p-detected-reachability",
            "private",
            "--p2p-detected-hole-punch",
            "blocked",
            "--p2p-detected-relay-unavailable",
            "--p2p-detected-probe-unstable",
        ]
        .into_iter(),
    )
    .expect("parse");
    let (_, detection) = build_live_node_network_policy_recommendation(
        &options,
        Some(&Libp2pReachabilitySnapshot {
            active_transport_kind: Some(LiveTransportKind::HolePunched),
            active_direct_path_count: 0,
            active_hole_punch_path_count: 1,
            active_relay_path_count: 1,
            relay_reservation_active: true,
            hole_punch_state: LiveHolePunchState::Viable,
            ..Libp2pReachabilitySnapshot::default()
        }),
    )
    .expect("recommendation");

    assert_eq!(
        detection.observed_reachability,
        Some(PeerReachabilityClass::Private)
    );
    assert_eq!(
        detection.hole_punch_viability,
        NodeHolePunchViability::Blocked
    );
    assert!(!detection.relay_available);
    assert!(!detection.probe_stable);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn node_network_policy_rejects_incompatible_runtime_role_combo() {
    let err = NodeConfig::new("node-a", "world-a", NodeRole::Observer)
        .expect("config")
        .with_network_policy(NodeNetworkPolicy {
            deployment_mode: PeerDeploymentMode::ValidatorHidden,
            node_role_claim: PeerNodeRole::ValidatorCore,
        })
        .expect_err("observer cannot claim validator_core");
    assert!(
        matches!(err, oasis7_node::NodeError::InvalidConfig { reason } if reason.contains("cannot use network node_role_claim"))
    );
}

#[cfg(feature = "test_tier_full")]
#[test]
fn build_node_replication_config_uses_storage_profile_budget() {
    let mut private_key_bytes = [0_u8; 32];
    getrandom::fill(&mut private_key_bytes).expect("OS randomness unavailable");
    let signing_key = SigningKey::from_bytes(&private_key_bytes);
    let keypair = node_keypair_config::NodeKeypairConfig {
        private_key_hex: hex::encode(signing_key.to_bytes()),
        public_key_hex: hex::encode(signing_key.verifying_key().to_bytes()),
    };
    let storage_profile = StorageProfileConfig::for_profile(StorageProfile::ReleaseDefault);
    let config = build_node_replication_config(
        "node-a",
        Path::new("custom/replication"),
        &keypair,
        &storage_profile,
        &[],
        &[],
        false,
    )
    .expect("replication config should build");

    assert_eq!(
        config.max_hot_commit_messages(),
        storage_profile.replication_max_hot_commit_messages
    );
    assert_eq!(config.root_dir, Path::new("custom/replication"));
}

#[cfg(feature = "test_tier_full")]
#[test]
fn live_reachability_snapshot_promotes_public_entry_from_autonat_probe() {
    let options = parse_options(["--node-role", "observer"].into_iter()).expect("parse");
    let (recommendation, detection) = build_live_node_network_policy_recommendation(
        &options,
        Some(&Libp2pReachabilitySnapshot {
            autonat_status: LiveAutoNatStatus::Public,
            public_port_reachability: LivePublicPortReachability::Reachable,
            observed_public_addr: Some("/dns4/public.example/tcp/4001".to_string()),
            confirmed_external_direct_addrs: vec!["/dns4/public.example/tcp/4001".to_string()],
            ..Libp2pReachabilitySnapshot::default()
        }),
    )
    .expect("recommendation");

    assert_eq!(
        detection.observed_reachability,
        Some(PeerReachabilityClass::Public)
    );
    assert_eq!(detection.autonat_status, NodeAutoNatStatus::Public);
    assert_eq!(
        detection.public_port_reachability,
        NodePublicPortReachability::Reachable
    );
    assert!(detection.probe_stable);
    assert_eq!(
        recommendation.recommended_user_mode,
        NodeUserMode::PublicEntry
    );
}

#[cfg(feature = "test_tier_full")]
#[test]
fn build_replication_remote_writer_allowlist_uses_only_validator_keys() {
    let validator_signers = ["bbbb".to_string(), "aaaa".to_string(), "bbbb".to_string()];

    let allowlist = build_replication_remote_writer_allowlist(validator_signers.iter());

    assert_eq!(allowlist, vec!["aaaa".to_string(), "bbbb".to_string()]);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn build_replication_fetch_requester_allowlist_combines_validator_and_explicit_keys() {
    let validator_signers = ["bbbb".to_string(), "aaaa".to_string(), "bbbb".to_string()];
    let explicit = vec!["cccc".to_string(), "aaaa".to_string(), "cccc".to_string()];

    let allowlist =
        build_replication_fetch_requester_allowlist(validator_signers.iter(), explicit.as_slice());

    assert_eq!(
        allowlist,
        vec!["aaaa".to_string(), "bbbb".to_string(), "cccc".to_string()]
    );
}
