#![cfg_attr(not(feature = "test_tier_full"), allow(dead_code, unused_imports))]
use super::cli::TrafficProfile;
use super::cli::parse_validator_signer_public_key_spec;
use super::status_server_support::status_http_request_is_complete;
use super::{
    CliOptions, DEFAULT_NODE_ID, DEFAULT_REPLICATION_NETWORK_LISTEN, DEFAULT_STATUS_BIND,
    DEFAULT_WORLD_ID, apply_traffic_profile_to_node_config,
    build_chain_balances_payload_from_world, build_default_peer_record,
    build_default_replication_network_config, build_live_node_network_policy_recommendation,
    build_node_replication_config, build_replication_fetch_requester_allowlist,
    build_replication_remote_writer_allowlist, node_keypair_config, parse_options,
    parse_validator_spec, reserve_startup_reconcile_bind_guard,
};
use ed25519_dalek::SigningKey;
use oasis7_node::{
    Libp2pReachabilitySnapshot, LiveAutoNatStatus, LiveHolePunchState, LivePublicPortReachability,
    LiveTransportKind, NodeAutoNatStatus, NodeConfig, NodeHolePunchViability, NodeNetworkPolicy,
    NodePublicPortReachability, NodeRole, NodeUserMode,
};
use oasis7_proto::distributed_dht::{
    PeerDeploymentMode, PeerDiscoverySource, PeerNodeRole, PeerReachabilityClass,
};
use oasis7_proto::storage_profile::{StorageProfile, StorageProfileConfig};
use std::net::{TcpListener, UdpSocket};
use std::path::Path;

fn unused_loopback_tcp_addr() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("reserve unused tcp port");
    listener.local_addr().expect("tcp addr").to_string()
}

#[test]
fn status_http_request_waits_for_full_content_length_body() {
    let partial = b"POST /v1/chain/gameplay/submit HTTP/1.1\r\nContent-Length: 11\r\n\r\n{\"ok\":";
    assert!(
        !status_http_request_is_complete(partial).expect("partial request should parse headers")
    );

    let complete =
        b"POST /v1/chain/gameplay/submit HTTP/1.1\r\nContent-Length: 11\r\n\r\n{\"ok\":true}";
    assert!(status_http_request_is_complete(complete).expect("complete request should parse"));
}

#[test]
fn status_http_request_without_body_is_complete_after_headers() {
    let request = b"GET /v1/chain/status HTTP/1.1\r\nHost: 127.0.0.1:5121\r\n\r\n";
    assert!(status_http_request_is_complete(request).expect("GET request should parse"));
}

#[test]
fn parse_options_defaults() {
    let options = parse_options(std::iter::empty()).expect("parse should succeed");
    assert_eq!(options.node_id, DEFAULT_NODE_ID);
    assert_eq!(options.world_id, DEFAULT_WORLD_ID);
    assert_eq!(options.status_bind, DEFAULT_STATUS_BIND);
    assert_eq!(options.storage_profile, StorageProfile::DevLocal);
    assert_eq!(options.traffic_profile, TrafficProfile::Default);
    assert_eq!(options.p2p_user_mode, NodeUserMode::AutoJoin);
    assert_eq!(
        options.p2p_peer_record_publication,
        oasis7_client_api::development_node_config::DevelopmentPeerRecordPublicationModeV1::V1Legacy
    );
    assert!(!options.initialize_peer_record_publication);
    assert!(!options.p2p_accept_public_entry);
    assert_eq!(options.p2p_detected_reachability, None);
    assert_eq!(
        options.p2p_detected_hole_punch_viability,
        NodeHolePunchViability::Unknown
    );
    assert!(!options.p2p_detected_relay_available);
    assert!(!options.p2p_detected_probe_stable);
    assert!(!options.p2p_detected_reachability_explicit);
    assert!(!options.p2p_detected_hole_punch_viability_explicit);
    assert!(!options.p2p_detected_relay_available_explicit);
    assert!(!options.p2p_detected_probe_stable_explicit);
    assert!(!options.node_auto_attest_all_validators);
    assert!(options.node_validators.is_empty());
    assert!(options.reward_runtime_enabled);
    assert!(options.reward_runtime_epoch_duration_secs.is_none());
    let pos_defaults = oasis7_client_api::chain_pos_defaults::defaults();
    assert_eq!(options.pos_slot_duration_ms, pos_defaults.slot_duration_ms);
    assert_eq!(options.pos_ticks_per_slot, pos_defaults.ticks_per_slot);
    assert_eq!(
        options.pos_proposal_tick_phase,
        pos_defaults.proposal_tick_phase
    );
    assert!(!options.pos_adaptive_tick_scheduler_enabled);
    assert!(options.pos_slot_clock_genesis_unix_ms.is_none());
    assert_eq!(
        options.pos_max_past_slot_lag,
        pos_defaults.max_past_slot_lag
    );
    assert!(options.replication_network_listen_addrs.is_empty());
    assert!(options.replication_network_bootstrap_peers.is_empty());
    assert!(options.replication_fetch_requester_public_keys.is_empty());
    assert!(options.provider_backed_bootstrap_authority_paths.is_empty());
    assert!(options.deployment_inventory_path.is_none());
    assert!(options.runtime_root.is_none());
    assert!(options.replication_root.is_none());
    assert_eq!(options.p2p_max_ipv4_subnet_active_peers, None);
}

#[test]
fn parse_options_reads_custom_values() {
    let options = parse_options(
        [
            "--node-id",
            "node-a",
            "--world-id",
            "live-foo",
            "--storage-profile",
            "soak_forensics",
            "--traffic-profile",
            "triad_low_traffic",
            "--status-bind",
            "127.0.0.1:6221",
            "--node-role",
            "storage",
            "--node-tick-ms",
            "350",
            "--pos-slot-duration-ms",
            "8000",
            "--pos-ticks-per-slot",
            "10",
            "--pos-proposal-tick-phase",
            "9",
            "--pos-adaptive-tick-scheduler",
            "--pos-slot-clock-genesis-unix-ms",
            "1700000000000",
            "--pos-max-past-slot-lag",
            "32",
            "--node-validator",
            "node-a:55",
            "--node-validator",
            "node-b:45",
            "--node-auto-attest-all",
            "--p2p-max-ipv4-subnet-active-peers",
            "3",
            "--execution-world-dir",
            "custom/world",
            "--provider-bootstrap-authority",
            "authority-a.json",
            "--provider-bootstrap-authority",
            "authority-b.json",
            "--runtime-root",
            "custom/runtime",
            "--replication-root",
            "custom/replication",
            "--reward-runtime-epoch-duration-secs",
            "60",
            "--reward-points-per-credit",
            "100",
            "--reward-runtime-auto-redeem",
            "--reward-initial-reserve-power-units",
            "50000",
        ]
        .into_iter(),
    )
    .expect("parse should succeed");

    assert_eq!(options.node_id, "node-a");
    assert_eq!(options.world_id, "live-foo");
    assert_eq!(options.storage_profile, StorageProfile::SoakForensics);
    assert_eq!(options.traffic_profile, TrafficProfile::TriadLowTraffic);
    assert_eq!(options.status_bind, "127.0.0.1:6221");
    assert_eq!(options.node_role.as_str(), "storage");
    assert_eq!(options.p2p_deployment_mode, PeerDeploymentMode::Private);
    assert_eq!(options.p2p_node_role, PeerNodeRole::FullStorage);
    assert_eq!(options.node_tick_ms, 350);
    assert_eq!(options.pos_slot_duration_ms, 8_000);
    assert_eq!(options.pos_ticks_per_slot, 10);
    assert_eq!(options.pos_proposal_tick_phase, 9);
    assert!(options.pos_adaptive_tick_scheduler_enabled);
    assert_eq!(
        options.pos_slot_clock_genesis_unix_ms,
        Some(1_700_000_000_000)
    );
    assert_eq!(options.pos_max_past_slot_lag, 32);
    assert_eq!(options.node_validators.len(), 2);
    assert!(options.node_validator_signer_public_keys.is_empty());
    assert!(options.node_auto_attest_all_validators);
    assert_eq!(options.p2p_max_ipv4_subnet_active_peers, Some(3));
    assert_eq!(options.reward_runtime_epoch_duration_secs, Some(60));
    assert_eq!(options.reward_points_per_credit, 100);
    assert!(options.reward_runtime_auto_redeem);
    assert_eq!(options.reward_initial_reserve_power_units, 50_000);
    assert_eq!(
        options.provider_backed_bootstrap_authority_paths,
        vec![
            Path::new("authority-a.json").to_path_buf(),
            Path::new("authority-b.json").to_path_buf(),
        ]
    );
    assert!(options.deployment_inventory_path.is_none());
    assert_eq!(
        options
            .execution_world_dir
            .as_ref()
            .map(|p| p.to_string_lossy().to_string()),
        Some("custom/world".to_string())
    );
    assert_eq!(
        options
            .runtime_root
            .as_ref()
            .map(|p| p.to_string_lossy().to_string()),
        Some("custom/runtime".to_string())
    );
    assert_eq!(
        options
            .replication_root
            .as_ref()
            .map(|p| p.to_string_lossy().to_string()),
        Some("custom/replication".to_string())
    );
}

#[test]
fn parse_options_rejects_invalid_peer_limit_status_bind_and_unbound_gossip_peer() {
    let cases = [
        (
            ["--p2p-max-ipv4-subnet-active-peers", "0"],
            "positive integer",
        ),
        (["--status-bind", "127.0.0.1"], "<host:port>"),
        (
            ["--node-gossip-peer", "127.0.0.1:9001"],
            "requires --node-gossip-bind",
        ),
    ];
    for (args, expected) in cases {
        let err = parse_options(args.into_iter()).expect_err("invalid CLI option");
        assert!(err.contains(expected), "{err}");
    }
}

#[test]
fn startup_reconcile_bind_guard_rejects_occupied_or_unsupported_binds() {
    let occupied_status = TcpListener::bind("127.0.0.1:0").expect("reserve status port");
    let occupied_status_addr = occupied_status
        .local_addr()
        .expect("status addr")
        .to_string();
    let mut status_opts =
        parse_options(["--status-bind", occupied_status_addr.as_str()].into_iter())
            .expect("parse options");
    status_opts.replication_network_listen_addrs = vec!["/ip4/127.0.0.1/tcp/0".to_string()];
    assert!(
        reserve_startup_reconcile_bind_guard(&status_opts)
            .expect_err("occupied status bind must fail")
            .contains("startup reconcile preflight failed: status bind")
    );

    let occupied_v4 = TcpListener::bind("127.0.0.1:0").expect("reserve replication port");
    let v4_port = occupied_v4.local_addr().expect("replication addr").port();
    let mut cases = vec![(
        format!("/ip4/127.0.0.1/tcp/{v4_port}"),
        "startup reconcile preflight failed: replication tcp listen",
    )];
    let occupied_v6 = TcpListener::bind("[::1]:0").ok();
    if let Some(ref listener) = occupied_v6 {
        let v6_port = listener.local_addr().expect("ipv6 replication addr").port();
        cases.push((
            format!("/ip6/::1/tcp/{v6_port}"),
            "startup reconcile preflight failed: replication tcp listen",
        ));
    }
    cases.push((
        "/dns4/example.test/tcp/30333".to_string(),
        "unsupported replication listen address",
    ));

    for (listen_addr, expected) in cases {
        let status_addr = unused_loopback_tcp_addr();
        let mut options = parse_options(["--status-bind", status_addr.as_str()].into_iter())
            .expect("parse options");
        options.replication_network_listen_addrs = vec![listen_addr];
        let err = reserve_startup_reconcile_bind_guard(&options)
            .expect_err("invalid or occupied replication listen must fail");
        assert!(err.contains(expected), "unexpected error: {err}");
    }
}

#[test]
fn startup_reconcile_bind_guard_rejects_occupied_gossip_bind() {
    let occupied = UdpSocket::bind("127.0.0.1:0").expect("reserve gossip port");
    let gossip_addr = occupied.local_addr().expect("gossip addr").to_string();
    let mut options = parse_options(
        [
            "--status-bind",
            unused_loopback_tcp_addr().as_str(),
            "--node-gossip-bind",
            gossip_addr.as_str(),
        ]
        .into_iter(),
    )
    .expect("parse options");
    options.replication_network_listen_addrs = vec!["/ip4/127.0.0.1/tcp/0".to_string()];

    let err = reserve_startup_reconcile_bind_guard(&options)
        .expect_err("occupied gossip bind must fail before startup reconcile");
    assert!(err.contains("startup reconcile preflight failed: gossip bind"));
}

#[test]
fn parse_options_reads_validator_signer_public_key_overrides() {
    let options = parse_options(
        [
            "--node-validator",
            "node-a:55",
            "--node-validator-signer-public-key",
            "node-a:1111111111111111111111111111111111111111111111111111111111111111",
        ]
        .into_iter(),
    )
    .expect("parse should succeed");

    assert_eq!(
        options
            .node_validator_signer_public_keys
            .get("node-a")
            .map(String::as_str),
        Some("1111111111111111111111111111111111111111111111111111111111111111")
    );
}

#[test]
fn parse_validator_signer_public_key_spec_rejects_missing_public_key() {
    let err = parse_validator_signer_public_key_spec("node-a:")
        .expect_err("missing signer public key must fail");
    assert!(err.contains("public_key_hex cannot be empty"));
}

#[test]
fn sequencer_requires_execution_commit_but_all_runtime_roles_materialize_execution_state() {
    assert!(super::node_role_requires_execution_commit(
        NodeRole::Sequencer
    ));
    assert!(!super::node_role_requires_execution_commit(
        NodeRole::Observer
    ));
    assert!(!super::node_role_requires_execution_commit(
        NodeRole::Storage
    ));

    for role in [NodeRole::Sequencer, NodeRole::Observer, NodeRole::Storage] {
        assert!(
            super::node_role_materializes_execution_state(role),
            "expected {role:?} to materialize execution state"
        );
    }
}

#[cfg(feature = "test_tier_full")]
#[test]
fn parse_options_reads_replication_network_addresses() {
    let options = parse_options(
        [
            "--replication-network-listen",
            "/ip4/127.0.0.1/tcp/19641",
            "--replication-network-listen",
            "/ip4/127.0.0.1/udp/19642/quic-v1",
            "--replication-network-peer",
            "/ip4/127.0.0.1/tcp/19651",
            "--replication-network-peer",
            "/ip4/127.0.0.1/udp/19652/quic-v1",
        ]
        .into_iter(),
    )
    .expect("parse should succeed");

    assert_eq!(
        options
            .replication_network_listen_addrs
            .iter()
            .map(|addr| addr.to_string())
            .collect::<Vec<_>>(),
        vec![
            "/ip4/127.0.0.1/tcp/19641".to_string(),
            "/ip4/127.0.0.1/udp/19642/quic-v1".to_string(),
        ]
    );
    assert_eq!(
        options
            .replication_network_bootstrap_peers
            .iter()
            .map(|addr| addr.to_string())
            .collect::<Vec<_>>(),
        vec![
            "/ip4/127.0.0.1/tcp/19651".to_string(),
            "/ip4/127.0.0.1/udp/19652/quic-v1".to_string(),
        ]
    );
}

#[cfg(feature = "test_tier_full")]
#[test]
fn parse_options_reads_replication_fetch_requester_public_keys() {
    let options = parse_options(
        [
            "--replication-fetch-requester-public-key",
            "deadbeef",
            "--replication-fetch-requester-public-key",
            "cafebabe",
        ]
        .into_iter(),
    )
    .expect("parse should succeed");

    assert_eq!(
        options.replication_fetch_requester_public_keys,
        vec!["deadbeef".to_string(), "cafebabe".to_string()]
    );
}

#[cfg(feature = "test_tier_full")]
#[test]
fn parse_options_rejects_proposal_tick_phase_out_of_range() {
    let err = parse_options(
        [
            "--pos-ticks-per-slot",
            "4",
            "--pos-proposal-tick-phase",
            "4",
        ]
        .into_iter(),
    )
    .expect_err("proposal tick phase out of range");
    assert!(err.contains("--pos-proposal-tick-phase"));
}

#[cfg(feature = "test_tier_full")]
#[test]
fn parse_options_rejects_unknown_storage_and_traffic_profiles() {
    let s_err = parse_options(["--storage-profile", "unknown"].into_iter()).unwrap_err();
    assert!(s_err.contains("dev_local") && s_err.contains("soak_forensics"));
    let t_err = parse_options(["--traffic-profile", "burst_mode"].into_iter()).unwrap_err();
    assert!(t_err.contains("triad_low_traffic"));
}

#[cfg(feature = "test_tier_full")]
#[test]
fn parse_validator_spec_rejects_zero_stake() {
    let err = parse_validator_spec("node-a:0").expect_err("should reject");
    assert!(err.contains("positive integer"));
}

#[cfg(feature = "test_tier_full")]
#[test]
fn balances_payload_reports_empty_world_without_error() {
    let world = oasis7_runtime_world_host::world::new();
    let payload = build_chain_balances_payload_from_world(
        "node-a",
        "live-a",
        std::path::Path::new("/tmp/empty"),
        &world,
    );
    assert!(payload.ok);
    assert!(payload.load_error.is_none());
    assert_eq!(payload.node_power_credit_balance, 0);
    assert_eq!(payload.reward_mint_record_count, 0);
    assert!(payload.recent_reward_mint_records.is_empty());
}

#[cfg(feature = "test_tier_full")]
#[test]
fn parse_options_rejects_unknown_option() {
    let err = parse_options(["--unknown"].into_iter()).expect_err("should fail");
    assert!(err.contains("unknown option"));
}

fn hosted_local_mock_chain_args() -> Vec<String> {
    vec![
        "--chain-local-standalone-test".to_string(),
        "--local-test-provider-authority".to_string(),
        "authority.json".to_string(),
        "--local-test-provider-wasm".to_string(),
        "provider.wasm".to_string(),
        "--local-test-provider-metadata".to_string(),
        "provider.metadata.json".to_string(),
        "--local-test-provider-finality-block-hash".to_string(),
        format!("blake3:{}", "0".repeat(64)),
        "--local-test-provider-session-mode".to_string(),
        "hosted_public_join".to_string(),
        "--agent-decision-source".to_string(),
        "provider_backed".to_string(),
        "--agent-provider-backend".to_string(),
        "provider_local_mock".to_string(),
        "--agent-provider-contract".to_string(),
        "worldsim_provider_v1".to_string(),
        "--agent-provider-transport".to_string(),
        "loopback_http".to_string(),
        "--agent-execution-lane".to_string(),
        "player_parity".to_string(),
    ]
}

#[cfg(feature = "test_tier_required")]
#[test]
fn parse_options_accepts_hosted_local_mock_funding_tuple() {
    let args = hosted_local_mock_chain_args();
    let options = parse_options(args.iter().map(String::as_str))
        .expect("chain runtime should admit the explicit test-tier tuple");
    assert!(options.chain_local_standalone_test);
    assert_eq!(
        options.agent_decision_source.as_deref(),
        Some("provider_backed")
    );
    assert_eq!(
        options.agent_provider_backend.as_deref(),
        Some("provider_local_mock")
    );
    assert_eq!(
        options.agent_provider_contract.as_deref(),
        Some("worldsim_provider_v1")
    );
    assert_eq!(
        options.agent_provider_transport.as_deref(),
        Some("loopback_http")
    );
    assert_eq!(
        options.agent_execution_lane.as_deref(),
        Some("player_parity")
    );
}

#[cfg(not(feature = "test_tier_required"))]
#[test]
fn parse_options_rejects_hosted_local_mock_funding_without_test_tier() {
    let args = hosted_local_mock_chain_args();
    let error = parse_options(args.iter().map(String::as_str))
        .expect_err("production chain runtime must reject Hosted local-mock funding");
    assert!(error.contains("test_tier_required"), "{error}");
}

#[cfg(feature = "test_tier_required")]
#[test]
fn parse_options_rejects_hosted_local_mock_funding_with_wrong_tuple() {
    let mut args = hosted_local_mock_chain_args();
    let index = args
        .iter()
        .position(|arg| arg == "player_parity")
        .expect("execution lane argument");
    args[index] = "headless_agent".to_string();
    let error = parse_options(args.iter().map(String::as_str))
        .expect_err("Hosted local-mock funding must require player_parity");
    assert!(error.contains("player_parity"), "{error}");
}

#[cfg(feature = "test_tier_required")]
#[test]
fn parse_options_rejects_hosted_local_mock_funding_without_authority_setup() {
    let mut args = hosted_local_mock_chain_args();
    for flag in [
        "--local-test-provider-authority",
        "--local-test-provider-wasm",
        "--local-test-provider-metadata",
        "--local-test-provider-finality-block-hash",
        "--local-test-provider-session-mode",
    ] {
        let index = args
            .iter()
            .position(|arg| arg == flag)
            .expect("local provider argument");
        args.drain(index..=index + 1);
    }
    let error = parse_options(args.iter().map(String::as_str))
        .expect_err("provider tuple must not grant synthetic local authority");
    assert!(
        error.contains(
            "explicit local-provider/agent engineering options require complete provider setup"
        ),
        "{error}"
    );
}

#[path = "oasis7_chain_runtime_replication_and_reachability_tests.rs"]
mod replication_and_reachability_tests;

#[path = "oasis7_chain_runtime_tests_network.rs"]
mod network_tests;

#[path = "cli_contract_tests.rs"]
mod cli_contract_tests;

#[cfg(feature = "test_tier_full")]
#[test]
fn engineering_parser_rejects_deployment_authority_and_malformed_signer_keys() {
    let error =
        parse_options(["--deployment-inventory", "custom/inventory.json"].into_iter()).unwrap_err();
    assert!(error.contains("engineering typed runtime cannot consume manifest/formal/guarded/deployment authority inputs"));
    let error = parse_options(
        [
            "--node-validator",
            "node-a:55",
            "--node-validator-signer-public-key",
            "node-a:deadbeef",
        ]
        .into_iter(),
    )
    .unwrap_err();
    assert!(error.contains("engineering validator signer identity is invalid or rebound"));
}

#[path = "resource_budget_tests.rs"]
mod resource_budget_tests;
const _: () = {
    let _ = super::feedback_p2p_config_for_role;
};
