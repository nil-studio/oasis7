use std::env;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use super::runtime_paths::repo_root_dir;
use super::{
    ChainRuntimeStatus, CliOptions, DEFAULT_CHAIN_NODE_ID, DEFAULT_CHAIN_STATUS_BIND,
    DEFAULT_LISTEN_BIND, LauncherConfig, ProcessState, ServiceState, build_chain_runtime_args,
    build_game_url, build_launcher_args, build_launcher_args_with_launcher_bin,
    parse_chain_replication_bootstrap_peers, parse_chain_validators, parse_host_port,
    parse_options, parse_port, remap_transfer_runtime_target, stop_chain_process, stop_process,
    validate_chain_config, validate_game_config, validate_game_config_with_launcher_bin,
};
use oasis7_client_api::default_chain_replication_bootstrap_peers_csv;
use oasis7_proto::storage_profile::StorageProfile;

fn contains_issue(issues: &[String], text: &str) -> bool {
    issues.iter().any(|item| item.contains(text))
}

#[test]
fn parse_options_defaults() {
    let options = parse_options(std::iter::empty()).expect("parse options");
    assert_eq!(options.listen_bind, DEFAULT_LISTEN_BIND);
    assert_eq!(options.initial_config.deployment_mode, "hosted_public_join");
    assert!(options.initial_config.chain_world_id.is_empty());
    assert_eq!(
        options.initial_config.chain_status_bind,
        DEFAULT_CHAIN_STATUS_BIND
    );
    assert_eq!(options.initial_config.chain_network_tier_manifest, "");
    assert_eq!(options.initial_config.chain_network_tier, "local_devnet");
    assert_eq!(
        options.initial_config.chain_storage_profile,
        StorageProfile::DevLocal.as_str()
    );
    assert_eq!(options.initial_config.chain_p2p_user_mode, "auto_join");
    assert!(!options.initial_config.chain_p2p_accept_public_entry);
    assert_eq!(
        options.initial_config.chain_replication_bootstrap_peers,
        default_chain_replication_bootstrap_peers_csv()
    );
    assert_eq!(options.initial_config.chain_pos_slot_duration_ms, "8000");
    assert_eq!(options.initial_config.chain_pos_ticks_per_slot, "10");
    assert_eq!(options.initial_config.chain_pos_proposal_tick_phase, "9");
    assert!(
        !options
            .initial_config
            .chain_pos_adaptive_tick_scheduler_enabled
    );
    assert_eq!(
        options.initial_config.chain_pos_slot_clock_genesis_unix_ms,
        ""
    );
    assert_eq!(options.initial_config.chain_pos_max_past_slot_lag, "256");
    assert!(options.initial_config.llm_enabled);
    assert!(!options.initial_config.chain_enabled);
    assert!(!options.initial_config.auto_open_browser);
    assert!(
        options
            .initial_config
            .chain_node_id
            .starts_with(&format!("{DEFAULT_CHAIN_NODE_ID}-fresh-"))
    );
}

#[test]
fn parse_options_accepts_overrides() {
    let options = parse_options([
        "--listen-bind",
        "127.0.0.1:7510",
        "--deployment-mode",
        "hosted_public_join",
        "--launcher-bin",
        "/tmp/oasis7_game_launcher",
        "--chain-runtime-bin",
        "/tmp/oasis7_chain_runtime",
        "--chain-world-id",
        "world-explicit",
        "--live-bind",
        "127.0.0.1:6200",
        "--web-bind",
        "127.0.0.1:6201",
        "--viewer-host",
        "127.0.0.1",
        "--viewer-port",
        "4777",
        "--viewer-static-dir",
        "./web",
        "--with-llm",
        "--chain-disable",
        "--open-browser",
        "--chain-storage-profile",
        "release_default",
        "--chain-p2p-user-mode",
        "public_entry",
        "--chain-p2p-accept-public-entry",
        "--chain-replication-network-peer",
        "/ip4/127.0.0.1/tcp/4100",
        "--chain-replication-network-peer",
        "/dns4/bootstrap.example/tcp/4101",
        "--chain-pos-slot-duration-ms",
        "8000",
        "--chain-pos-ticks-per-slot",
        "10",
        "--chain-pos-proposal-tick-phase",
        "9",
        "--chain-pos-adaptive-tick-scheduler",
        "--chain-pos-slot-clock-genesis-unix-ms",
        "1700000000000",
        "--chain-pos-max-past-slot-lag",
        "32",
    ])
    .expect("parse overrides");

    assert_eq!(options.listen_bind, "127.0.0.1:7510");
    assert_eq!(options.initial_config.deployment_mode, "hosted_public_join");
    assert_eq!(options.launcher_bin, "/tmp/oasis7_game_launcher");
    assert_eq!(options.chain_runtime_bin, "/tmp/oasis7_chain_runtime");
    assert_eq!(options.initial_config.chain_world_id, "world-explicit");
    assert_eq!(options.initial_config.live_bind, "127.0.0.1:6200");
    assert_eq!(options.initial_config.web_bind, "127.0.0.1:6201");
    assert_eq!(options.initial_config.viewer_host, "127.0.0.1");
    assert_eq!(options.initial_config.viewer_port, "4777");
    assert_eq!(
        options.initial_config.launcher_bin,
        "/tmp/oasis7_game_launcher"
    );
    assert_eq!(
        options.initial_config.chain_runtime_bin,
        "/tmp/oasis7_chain_runtime"
    );
    assert_eq!(
        options.initial_config.chain_storage_profile,
        "release_default"
    );
    assert_eq!(options.initial_config.chain_network_tier_manifest, "");
    assert_eq!(options.initial_config.chain_network_tier, "local_devnet");
    assert_eq!(options.initial_config.chain_p2p_user_mode, "public_entry");
    assert!(options.initial_config.chain_p2p_accept_public_entry);
    assert_eq!(
        options.initial_config.chain_replication_bootstrap_peers,
        "/ip4/127.0.0.1/tcp/4100,/dns4/bootstrap.example/tcp/4101"
    );
    assert_eq!(options.initial_config.chain_pos_slot_duration_ms, "8000");
    assert_eq!(options.initial_config.chain_pos_ticks_per_slot, "10");
    assert_eq!(options.initial_config.chain_pos_proposal_tick_phase, "9");
    assert!(
        options
            .initial_config
            .chain_pos_adaptive_tick_scheduler_enabled
    );
    assert_eq!(
        options.initial_config.chain_pos_slot_clock_genesis_unix_ms,
        "1700000000000"
    );
    assert_eq!(options.initial_config.chain_pos_max_past_slot_lag, "32");
    assert!(options.initial_config.llm_enabled);
    assert!(!options.initial_config.chain_enabled);
    assert!(options.initial_config.auto_open_browser);
}

#[test]
fn parse_options_forces_chain_disable_for_hosted_public_join() {
    let options = parse_options(["--deployment-mode", "hosted_public_join", "--chain-enable"])
        .expect("parse hosted mode");
    assert_eq!(options.initial_config.deployment_mode, "hosted_public_join");
    assert!(!options.initial_config.chain_enabled);
}

#[test]
fn parse_options_collects_repeat_validators_and_bootstrap_peers() {
    let options = parse_options([
        "--chain-node-validator",
        "node-a:40",
        "--chain-node-validator",
        "node-b:60",
        "--chain-replication-network-peer",
        "/ip4/127.0.0.1/tcp/4100",
        "--chain-replication-network-peer",
        "/dns4/bootstrap.example/tcp/4101",
    ])
    .expect("parse repeat chain options");

    assert_eq!(
        options.initial_config.chain_node_validators,
        "node-a:40,node-b:60"
    );
    assert_eq!(
        options.initial_config.chain_replication_bootstrap_peers,
        "/ip4/127.0.0.1/tcp/4100,/dns4/bootstrap.example/tcp/4101"
    );
}

#[test]
fn parse_options_rejects_unknown_option() {
    let err = parse_options(["--unknown"]).expect_err("unknown option should fail");
    assert!(err.contains("unknown option"));
}

#[test]
fn parse_options_rejects_unknown_deployment_mode() {
    let err = parse_options(["--deployment-mode", "invalid"])
        .expect_err("invalid deployment mode should fail");
    assert!(err.contains("hosted_public_join"));
}

#[test]
fn parse_options_ignores_chain_tuning_when_hosted_public_join_disables_chain() {
    let options = parse_options([
        "--chain-pos-ticks-per-slot",
        "4",
        "--chain-pos-proposal-tick-phase",
        "4",
    ])
    .expect("hosted public join disables local chain validation");
    assert_eq!(options.initial_config.deployment_mode, "hosted_public_join");
    assert!(!options.initial_config.chain_enabled);
    assert_eq!(options.initial_config.chain_pos_ticks_per_slot, "4");
    assert_eq!(options.initial_config.chain_pos_proposal_tick_phase, "4");
}

#[test]
fn parse_port_rejects_zero() {
    let err = parse_port("0", "viewer port").expect_err("zero port should fail");
    assert!(err.contains("1..=65535"));
}

#[test]
fn parse_host_port_accepts_ipv6() {
    let (host, port) = parse_host_port("[::1]:5011", "--web-bind").expect("ipv6 host:port");
    assert_eq!(host, "::1");
    assert_eq!(port, 5011);
}

#[test]
fn parse_host_port_rejects_unbracketed_ipv6() {
    let err = parse_host_port("::1:5011", "--web-bind").expect_err("should fail");
    assert!(err.contains("wrapped in []"));
}

#[test]
fn parse_chain_validators_rejects_invalid_format() {
    let err = parse_chain_validators("node-a").expect_err("should fail");
    assert!(err.contains("validator_id:stake"));
}

#[test]
fn parse_chain_replication_bootstrap_peers_rejects_non_multiaddr_text() {
    let err = parse_chain_replication_bootstrap_peers("127.0.0.1:4100")
        .expect_err("plain host:port should fail");
    assert!(err.contains("multiaddr"));
}

#[test]
fn web_launcher_rejects_old_scenario_cli_even_with_a_valid_world_id() {
    for args in [
        vec!["--scenario", "sandbox"],
        vec!["--scenario=sandbox"],
        vec!["--chain-world-id", "--scenario"],
        vec!["--chain-world-id", "--scenario=sandbox"],
        vec!["--chain-world-id", "world-explicit", "--scenario", ""],
    ] {
        let error = parse_options(args).unwrap_err();
        assert!(
            error.contains("--scenario is no longer accepted"),
            "{error}"
        );
        assert!(error.contains("--chain-world-id"), "{error}");
    }
}

#[test]
fn build_launcher_args_includes_chain_disable_when_off() {
    let config = LauncherConfig {
        deployment_mode: "hosted_public_join".to_string(),
        chain_enabled: false,
        viewer_static_dir: ".".to_string(),
        ..LauncherConfig::default()
    };
    let args = build_launcher_args(&config).expect("args");
    assert!(args.contains(&"--deployment-mode".to_string()));
    assert!(args.contains(&"hosted_public_join".to_string()));
    assert!(args.contains(&"--chain-disable".to_string()));
    assert!(args.contains(&"--with-llm".to_string()));
    assert!(args.contains(&"--no-open-browser".to_string()));
}

#[test]
fn build_launcher_args_keeps_chain_disabled_even_when_chain_config_is_on() {
    let config = LauncherConfig {
        deployment_mode: "hosted_public_join".to_string(),
        viewer_static_dir: ".".to_string(),
        chain_enabled: true,
        chain_status_bind: "127.0.0.1:6121".to_string(),
        chain_node_id: "chain-a".to_string(),
        chain_storage_profile: "soak_forensics".to_string(),
        chain_world_id: "live-chain-a".to_string(),
        chain_node_role: "storage".to_string(),
        chain_p2p_user_mode: "public_entry".to_string(),
        chain_p2p_accept_public_entry: true,
        chain_replication_bootstrap_peers:
            "/ip4/127.0.0.1/tcp/4100 /dns4/bootstrap.example/tcp/4101".to_string(),
        chain_node_tick_ms: "300".to_string(),
        chain_pos_slot_duration_ms: "8000".to_string(),
        chain_pos_ticks_per_slot: "10".to_string(),
        chain_pos_proposal_tick_phase: "9".to_string(),
        chain_pos_adaptive_tick_scheduler_enabled: true,
        chain_pos_slot_clock_genesis_unix_ms: "1700000000000".to_string(),
        chain_pos_max_past_slot_lag: "32".to_string(),
        chain_node_validators: "chain-a:55,chain-b:45".to_string(),
        ..LauncherConfig::default()
    };
    let args = build_launcher_args(&config).expect("args");
    assert!(args.contains(&"--chain-disable".to_string()));
    assert!(!args.contains(&"--chain-enable".to_string()));
}

fn internal_local_playtest_chain_config() -> LauncherConfig {
    LauncherConfig {
        deployment_mode: "trusted_local_only".to_string(),
        viewer_static_dir: ".".to_string(),
        chain_enabled: true,
        chain_status_bind: "127.0.0.1:6121".to_string(),
        chain_node_id: "chain-a".to_string(),
        ..LauncherConfig::default()
    }
}

#[test]
fn web_launcher_chain_args_use_only_formal_default_or_explicit_world_id() {
    use super::control_plane::parse_config_request;
    use oasis7_client_api::bootstrap::FORMAL_RELEASE_DEFAULT_WORLD_ID;

    for (request, expected) in [
        (br#"{}"#.as_slice(), FORMAL_RELEASE_DEFAULT_WORLD_ID),
        (
            br#"{"chain_world_id":"  "}"#.as_slice(),
            FORMAL_RELEASE_DEFAULT_WORLD_ID,
        ),
        (
            br#"{"chain_world_id":"  actual-world  "}"#.as_slice(),
            "actual-world",
        ),
    ] {
        let config = parse_config_request(request, "chain start").unwrap();
        let args = build_chain_runtime_args(&LauncherConfig {
            chain_world_id: config.chain_world_id,
            ..internal_local_playtest_chain_config()
        })
        .unwrap();
        assert_eq!(
            args.windows(2)
                .find(|pair| pair[0] == "--world-id")
                .map(|pair| pair[1].as_str()),
            Some(expected),
        );
    }
}

#[test]
fn build_chain_runtime_args_includes_chain_overrides_for_internal_local_playtest() {
    let config = LauncherConfig {
        chain_storage_profile: "soak_forensics".to_string(),
        chain_world_id: "live-chain-a".to_string(),
        chain_node_role: "storage".to_string(),
        chain_p2p_user_mode: "public_entry".to_string(),
        chain_p2p_accept_public_entry: true,
        chain_replication_bootstrap_peers:
            "/ip4/127.0.0.1/tcp/4100 /dns4/bootstrap.example/tcp/4101".to_string(),
        chain_node_tick_ms: "300".to_string(),
        chain_pos_slot_duration_ms: "8000".to_string(),
        chain_pos_ticks_per_slot: "10".to_string(),
        chain_pos_proposal_tick_phase: "9".to_string(),
        chain_pos_adaptive_tick_scheduler_enabled: true,
        chain_pos_slot_clock_genesis_unix_ms: "1700000000000".to_string(),
        chain_pos_max_past_slot_lag: "32".to_string(),
        chain_node_validators: "chain-a:55,chain-b:45".to_string(),
        ..internal_local_playtest_chain_config()
    };
    let args = build_chain_runtime_args(&config).expect("args");
    assert!(args.contains(&"--status-bind".to_string()));
    assert!(args.contains(&"127.0.0.1:6121".to_string()));
    assert!(args.contains(&"--node-id".to_string()));
    assert!(args.contains(&"--storage-profile".to_string()));
    assert!(args.contains(&"soak_forensics".to_string()));
    assert!(args.contains(&"chain-a".to_string()));
    assert!(args.contains(&"--p2p-user-mode".to_string()));
    assert!(args.contains(&"public_entry".to_string()));
    assert!(args.contains(&"--p2p-accept-public-entry".to_string()));
    assert_eq!(
        args.iter()
            .filter(|value| value.as_str() == "--replication-network-peer")
            .count(),
        2
    );
    assert!(args.contains(&"/ip4/127.0.0.1/tcp/4100".to_string()));
    assert!(args.contains(&"/dns4/bootstrap.example/tcp/4101".to_string()));
    assert!(args.contains(&"--node-validator".to_string()));
    assert!(args.contains(&"chain-a:55".to_string()));
    assert!(args.contains(&"chain-b:45".to_string()));
    assert!(args.contains(&"--pos-slot-duration-ms".to_string()));
    assert!(args.contains(&"8000".to_string()));
    assert!(args.contains(&"--pos-ticks-per-slot".to_string()));
    assert!(args.contains(&"10".to_string()));
    assert!(args.contains(&"--pos-proposal-tick-phase".to_string()));
    assert!(args.contains(&"9".to_string()));
    assert!(args.contains(&"--pos-adaptive-tick-scheduler".to_string()));
    assert!(args.contains(&"--pos-slot-clock-genesis-unix-ms".to_string()));
    assert!(args.contains(&"1700000000000".to_string()));
    assert!(args.contains(&"--pos-max-past-slot-lag".to_string()));
    assert!(args.contains(&"32".to_string()));
    assert!(args.contains(&"--execution-world-dir".to_string()));
    assert!(
        args.contains(&"output/chain-runtime/chain-a/reward-runtime-execution-world".to_string())
    );
}

#[test]
fn build_chain_runtime_args_uses_network_tier_manifest_when_present() {
    let config = LauncherConfig {
        chain_network_tier_manifest: "/tmp/public-testnet.json".to_string(),
        chain_p2p_user_mode: "public_entry".to_string(),
        chain_p2p_accept_public_entry: true,
        chain_node_tick_ms: "300".to_string(),
        chain_pos_slot_duration_ms: "8000".to_string(),
        chain_pos_ticks_per_slot: "10".to_string(),
        chain_pos_proposal_tick_phase: "9".to_string(),
        chain_pos_adaptive_tick_scheduler_enabled: true,
        chain_pos_slot_clock_genesis_unix_ms: "1700000000000".to_string(),
        chain_pos_max_past_slot_lag: "32".to_string(),
        ..internal_local_playtest_chain_config()
    };
    let args = build_chain_runtime_args(&config).expect("args");
    assert!(args.contains(&"--network-tier-manifest".to_string()));
    assert!(args.contains(&"/tmp/public-testnet.json".to_string()));
    assert!(!args.contains(&"--storage-profile".to_string()));
    assert!(args.contains(&"--node-role".to_string()));
    assert!(args.contains(&"sequencer".to_string()));
}

#[test]
fn build_chain_runtime_args_resolves_public_testnet_tier_manifest() {
    let config = LauncherConfig {
        chain_network_tier: "public_testnet".to_string(),
        chain_p2p_user_mode: "public_entry".to_string(),
        chain_p2p_accept_public_entry: true,
        ..internal_local_playtest_chain_config()
    };
    let args = build_chain_runtime_args(&config).expect("args");
    let expected_manifest = repo_root_dir()
        .join("doc/testing/templates/network-tier-public-testnet.example.json")
        .to_string_lossy()
        .to_string();
    assert!(args.contains(&"--network-tier-manifest".to_string()));
    assert!(PathBuf::from(expected_manifest.as_str()).is_file());
    assert!(args.contains(&expected_manifest));
    assert!(!args.contains(&"--storage-profile".to_string()));
}

#[test]
fn build_chain_runtime_args_rejects_hosted_public_join() {
    let err = build_chain_runtime_args(&LauncherConfig {
        deployment_mode: "hosted_public_join".to_string(),
        chain_enabled: true,
        ..LauncherConfig::default()
    })
    .expect_err("hosted public join should block local chain runtime");
    assert!(err.contains("guest/player session lane"));
}

#[test]
fn build_chain_runtime_args_supports_all_storage_profiles() {
    for expected in ["dev_local", "release_default", "soak_forensics"] {
        let config = LauncherConfig {
            chain_node_id: format!("chain-{expected}"),
            chain_storage_profile: expected.to_string(),
            chain_world_id: "live-chain-a".to_string(),
            ..internal_local_playtest_chain_config()
        };
        let args = build_chain_runtime_args(&config).expect("args");
        assert!(args.contains(&"--storage-profile".to_string()));
        assert!(args.contains(&expected.to_string()));
    }
}

#[test]
fn build_chain_runtime_args_rejects_unknown_storage_profile() {
    let config = LauncherConfig {
        deployment_mode: "trusted_local_only".to_string(),
        chain_enabled: true,
        chain_storage_profile: "unknown".to_string(),
        ..LauncherConfig::default()
    };
    let err = build_chain_runtime_args(&config).expect_err("should fail");
    assert!(err.contains("dev_local"));
    assert!(err.contains("release_default"));
    assert!(err.contains("soak_forensics"));
}

#[test]
fn build_chain_runtime_args_requires_public_entry_confirmation() {
    let err = build_chain_runtime_args(&LauncherConfig {
        deployment_mode: "trusted_local_only".to_string(),
        chain_enabled: true,
        chain_status_bind: "127.0.0.1:6121".to_string(),
        chain_node_id: "chain-a".to_string(),
        chain_node_role: "storage".to_string(),
        chain_p2p_user_mode: "public_entry".to_string(),
        chain_p2p_accept_public_entry: false,
        chain_node_validators: "chain-a:100".to_string(),
        ..LauncherConfig::default()
    })
    .expect_err("public entry should require explicit confirmation");
    assert!(err.contains("explicit confirmation"));
}

#[test]
fn build_game_url_uses_request_host_for_wildcard_bindings() {
    let config = LauncherConfig {
        viewer_host: "0.0.0.0".to_string(),
        viewer_port: "4173".to_string(),
        web_bind: "0.0.0.0:5011".to_string(),
        deployment_mode: "hosted_public_join".to_string(),
        ..LauncherConfig::default()
    };
    let url = build_game_url(&config, Some("10.10.1.8"));
    assert!(url.starts_with(
        "http://10.10.1.8:4173/?render_mode=viewer&ws=ws%3A%2F%2F10.10.1.8%3A5011&hosted_access="
    ));
    assert!(url.contains("%22deployment_mode%22%3A%22hosted_public_join%22"));
    assert!(url.contains("%22local_chain_runtime%22%3A%22blocked_for_public_player_plane%22"));
    assert!(url.contains("%22node_admission%22%3A%22operator_managed_node_onboarding_only%22"));
    assert!(url.contains("%22action_matrix%22"));
}

#[test]
fn validate_game_config_reports_missing_required_fields() {
    let config = LauncherConfig {
        live_bind: "127.0.0.1".to_string(),
        web_bind: "127.0.0.1".to_string(),
        viewer_host: "".to_string(),
        viewer_port: "0".to_string(),
        viewer_static_dir: "/missing/dir".to_string(),
        chain_enabled: true,
        chain_status_bind: "127.0.0.1".to_string(),
        chain_node_id: "".to_string(),
        chain_storage_profile: "invalid".to_string(),
        chain_node_role: "invalid".to_string(),
        chain_p2p_user_mode: "invalid".to_string(),
        chain_node_tick_ms: "0".to_string(),
        chain_pos_slot_duration_ms: "0".to_string(),
        chain_pos_ticks_per_slot: "0".to_string(),
        chain_pos_proposal_tick_phase: "x".to_string(),
        chain_pos_slot_clock_genesis_unix_ms: "oops".to_string(),
        chain_pos_max_past_slot_lag: "-1".to_string(),
        chain_node_validators: "node-a".to_string(),
        ..LauncherConfig::default()
    };
    let issues = validate_game_config(&config);
    assert!(!issues.is_empty());
    assert!(contains_issue(&issues, "live bind"));
    assert!(contains_issue(&issues, "viewer host"));
    assert!(contains_issue(&issues, "viewer static directory"));
}

#[test]
fn validate_game_config_accepts_minimal_valid_setup() {
    let static_dir = make_temp_dir("oasis7_web_launcher_valid");
    let config = LauncherConfig {
        viewer_static_dir: static_dir.to_string_lossy().to_string(),
        chain_enabled: false,
        ..LauncherConfig::default()
    };
    let issues = validate_game_config(&config);
    assert!(issues.is_empty());
    let _ = fs::remove_dir_all(static_dir);
}

#[test]
fn validate_game_config_rejects_no_llm_playability_config() {
    let static_dir = make_temp_dir("oasis7_web_launcher_no_llm");
    let config = LauncherConfig {
        viewer_static_dir: static_dir.to_string_lossy().to_string(),
        llm_enabled: false,
        chain_enabled: false,
        ..LauncherConfig::default()
    };
    let issues = validate_game_config(&config);
    assert!(contains_issue(&issues, "llm must stay enabled"));
    let _ = fs::remove_dir_all(static_dir);
}

#[test]
fn validate_game_config_accepts_default_web_alias_using_service_launcher_path() {
    let bundle_root = make_temp_dir("oasis7_web_launcher_bundle");
    let bin_dir = bundle_root.join("bin");
    let web_dir = bundle_root.join("web");
    fs::create_dir_all(&bin_dir).expect("create bin dir");
    fs::create_dir_all(&web_dir).expect("create web dir");
    let launcher_bin = bin_dir.join("oasis7_game_launcher");
    fs::write(&launcher_bin, b"").expect("create launcher stub");

    let config = LauncherConfig {
        viewer_static_dir: "web".to_string(),
        launcher_bin: String::new(),
        chain_enabled: false,
        ..LauncherConfig::default()
    };

    let issues =
        validate_game_config_with_launcher_bin(&config, launcher_bin.to_string_lossy().as_ref());
    assert!(issues.is_empty());

    let args =
        build_launcher_args_with_launcher_bin(&config, launcher_bin.to_string_lossy().as_ref())
            .expect("launcher args");
    let viewer_static_index = args
        .iter()
        .position(|arg| arg == "--viewer-static-dir")
        .expect("viewer static flag");
    assert_eq!(
        fs::canonicalize(PathBuf::from(args[viewer_static_index + 1].as_str()))
            .expect("canonicalize resolved static dir"),
        fs::canonicalize(&web_dir).expect("canonicalize expected static dir")
    );

    let _ = fs::remove_dir_all(bundle_root);
}

#[test]
fn validate_game_config_accepts_bundle_relative_web_path_from_launcher_bin() {
    let bundle_root = make_temp_dir("oasis7_web_launcher_bundle_relative");
    let bundle_bin = bundle_root.join("bin");
    let launcher_bin = bundle_bin.join("oasis7_game_launcher");
    let bundle_web = bundle_root.join("web");
    fs::create_dir_all(&bundle_bin).expect("create bundle bin dir");
    fs::create_dir_all(&bundle_web).expect("create bundle web dir");
    fs::write(&launcher_bin, b"#!/bin/sh\n").expect("write fake launcher bin");

    let config = LauncherConfig {
        launcher_bin: launcher_bin.to_string_lossy().to_string(),
        viewer_static_dir: "web".to_string(),
        chain_enabled: false,
        ..LauncherConfig::default()
    };

    let issues = validate_game_config(&config);
    assert!(issues.is_empty());

    let _ = fs::remove_dir_all(bundle_root);
}

#[test]
fn validate_chain_config_reports_missing_required_fields() {
    let config = LauncherConfig {
        chain_enabled: true,
        chain_status_bind: "127.0.0.1".to_string(),
        chain_node_id: "".to_string(),
        chain_storage_profile: "invalid".to_string(),
        chain_node_role: "invalid".to_string(),
        chain_p2p_user_mode: "invalid".to_string(),
        chain_node_tick_ms: "0".to_string(),
        chain_pos_slot_duration_ms: "0".to_string(),
        chain_pos_ticks_per_slot: "4".to_string(),
        chain_pos_proposal_tick_phase: "4".to_string(),
        chain_pos_slot_clock_genesis_unix_ms: "oops".to_string(),
        chain_pos_max_past_slot_lag: "-1".to_string(),
        chain_replication_bootstrap_peers: "127.0.0.1:4100".to_string(),
        chain_node_validators: "node-a".to_string(),
        ..LauncherConfig::default()
    };
    let issues = validate_chain_config(&config);
    assert!(!issues.is_empty());
    assert!(contains_issue(&issues, "chain status bind"));
    assert!(contains_issue(&issues, "chain node id"));
    assert!(contains_issue(&issues, "chain storage profile"));
    assert!(contains_issue(&issues, "chain P2P user mode"));
    assert!(contains_issue(&issues, "bootstrap peers"));
    assert!(contains_issue(&issues, "chain pos"));
}

#[test]
fn validate_chain_config_requires_public_entry_confirmation() {
    let issues = validate_chain_config(&LauncherConfig {
        chain_enabled: true,
        chain_status_bind: "127.0.0.1:6121".to_string(),
        chain_node_id: "chain-a".to_string(),
        chain_node_role: "storage".to_string(),
        chain_p2p_user_mode: "public_entry".to_string(),
        chain_p2p_accept_public_entry: false,
        chain_node_validators: "chain-a:100".to_string(),
        ..LauncherConfig::default()
    });
    assert!(contains_issue(&issues, "explicit confirmation"));
}

#[test]
fn validate_chain_config_rejects_invalid_manifest_path() {
    let issues = validate_chain_config(&LauncherConfig {
        chain_enabled: true,
        chain_status_bind: "127.0.0.1:6121".to_string(),
        chain_node_id: "chain-a".to_string(),
        chain_network_tier_manifest: "/tmp/does-not-exist.json".to_string(),
        chain_node_role: "sequencer".to_string(),
        chain_p2p_user_mode: "auto_join".to_string(),
        chain_node_validators: "chain-a:100".to_string(),
        ..LauncherConfig::default()
    });
    assert!(contains_issue(
        &issues,
        "chain network tier manifest is invalid"
    ));
}

#[test]
fn cli_options_default_launcher_bin_is_not_empty() {
    let options = CliOptions::default();
    assert!(!options.launcher_bin.trim().is_empty());
    assert!(!options.chain_runtime_bin.trim().is_empty());
}

#[test]
fn remap_transfer_runtime_target_preserves_explorer_routes_and_query_parameters() {
    for (raw, from_prefix, to_prefix, expected) in [
        (
            "/api/chain/explorer/transactions?status=confirmed&limit=50",
            "/api/chain/explorer/transactions",
            "/v1/chain/explorer/transactions",
            "/v1/chain/explorer/transactions?status=confirmed&limit=50",
        ),
        (
            "/api/chain/explorer/blocks?cursor=50&limit=25",
            "/api/chain/explorer/blocks",
            "/v1/chain/explorer/blocks",
            "/v1/chain/explorer/blocks?cursor=50&limit=25",
        ),
        (
            "/api/chain/explorer/address?account_id=player:alice&limit=20",
            "/api/chain/explorer/address",
            "/v1/chain/explorer/address",
            "/v1/chain/explorer/address?account_id=player:alice&limit=20",
        ),
    ] {
        assert_eq!(
            remap_transfer_runtime_target(raw, from_prefix, to_prefix),
            expected
        );
    }
}

#[test]
fn stop_game_and_chain_process_noops_preserve_existing_error_states() {
    let mut state = ServiceState::new(
        "launcher".to_string(),
        "chain".to_string(),
        LauncherConfig::default(),
    );
    state.process_state = ProcessState::StartFailed("boot failed".to_string());
    state.chain_runtime_status = ChainRuntimeStatus::Unreachable("probe failed".to_string());

    stop_process(&mut state).expect("stop no-op should succeed");
    stop_chain_process(&mut state).expect("chain stop no-op should succeed");

    assert!(matches!(
        state.process_state,
        ProcessState::StartFailed(ref detail) if detail == "boot failed"
    ));
    assert!(matches!(
        state.chain_runtime_status,
        ChainRuntimeStatus::Unreachable(ref detail) if detail == "probe failed"
    ));
}

fn make_temp_dir(label: &str) -> PathBuf {
    let mut path = env::temp_dir();
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("time")
        .as_nanos();
    path.push(format!(
        "oasis7_oasis7_web_launcher_test_{label}_{}_{stamp}",
        std::process::id()
    ));
    fs::create_dir_all(&path).expect("create temp dir");
    path
}

#[path = "oasis7_web_launcher_gui_and_status_tests.rs"]
mod gui_and_status_tests;

#[test]
fn parse_options_rejects_retired_console_static_dir_flag() {
    let err = parse_options(["--console-static-dir", "/tmp/web-launcher-dist"]).unwrap_err();
    assert!(err.contains("--console-static-dir"), "{err}");
}
