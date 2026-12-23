use std::fs;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::Command;
use std::thread;

use super::{
    BUILTIN_LLM_DECISION_SOURCE, CliOptions, DEFAULT_AGENT_PROVIDER_CONNECT_TIMEOUT_MS,
    DEFAULT_AGENT_PROVIDER_PROFILE, DEFAULT_AGENT_PROVIDER_URL, DEFAULT_DEPLOYMENT_MODE,
    DEFAULT_INTERACTIVE_LLM_TIMEOUT_MS, DEFAULT_LIVE_BIND, DEFAULT_SCENARIO,
    DEFAULT_VIEWER_STATIC_DIR, DeploymentMode, GAME_STATIC_DIR_ENV, LLM_TIMEOUT_MS_ENV,
    LOCAL_BRIDGE_PROVIDER_BACKEND, LOCAL_MOCK_PROVIDER_BACKEND, LOOPBACK_HTTP_PROVIDER_TRANSPORT,
    PROVIDER_BACKED_DECISION_SOURCE, VIEWER_AGENT_DECISION_SOURCE_ENV,
    VIEWER_AGENT_EXECUTION_LANE_ENV, VIEWER_AGENT_PROVIDER_AUTH_TOKEN_ENV,
    VIEWER_AGENT_PROVIDER_BACKEND_ENV, VIEWER_AGENT_PROVIDER_CONNECT_TIMEOUT_MS_ENV,
    VIEWER_AGENT_PROVIDER_CONTRACT_ENV, VIEWER_AGENT_PROVIDER_DECISION_TIMEOUT_MS_ENV,
    VIEWER_AGENT_PROVIDER_MODE_ENV, VIEWER_AGENT_PROVIDER_PROFILE_ENV,
    VIEWER_AGENT_PROVIDER_TRANSPORT_ENV, VIEWER_AGENT_PROVIDER_URL_ENV, WORLDSIM_PROVIDER_CONTRACT,
    apply_viewer_live_env_overrides, build_game_url, build_gateway_command, parse_host_port,
    parse_options, query_runtime_bound_players, resolve_viewer_static_dir_with_override,
    viewer_dev_dist_candidates,
};
use oasis7_agent_api::ProviderExecutionMode;
use oasis7_client_api::viewer_protocol::{VIEWER_PROTOCOL_VERSION, ViewerRequest, ViewerResponse};

#[path = "provider_lineage_tests.rs"]
mod provider_lineage_tests;

#[path = "viewer_static_dir_tests.rs"]
mod viewer_static_dir_tests;
use viewer_static_dir_tests::make_temp_dir;
#[path = "launcher_endpoint_chain_tests.rs"]
mod launcher_endpoint_chain_tests;
#[path = "launcher_hosted_public_join_tests.rs"]
mod launcher_hosted_public_join_tests;
#[path = "launcher_static_http_tests.rs"]
mod launcher_static_http_tests;
#[path = "launcher_viewer_auth_bootstrap_tests.rs"]
mod launcher_viewer_auth_bootstrap_tests;

fn command_env_value(command: &Command, key: &str) -> Option<Option<String>> {
    command
        .get_envs()
        .find(|(env_key, _)| env_key.to_string_lossy() == key)
        .map(|(_, value)| value.map(|value| value.to_string_lossy().into_owned()))
}

fn make_generated_world_fixture(label: &str) -> std::path::PathBuf {
    let root = make_temp_dir(label);
    fs::create_dir_all(root.join("generated-scenario-world")).expect("create sidecar dir");
    fs::write(
        root.join("generated-scenario-world").join("snapshot.json"),
        "{}",
    )
    .expect("write sidecar snapshot");
    fs::write(
        root.join("generated-scenario-world").join("journal.json"),
        "{}",
    )
    .expect("write sidecar journal");
    fs::write(root.join("world-generation-provenance.json"), "{}").expect("write provenance");
    root
}

#[test]
fn parse_options_defaults() {
    let options = parse_options(std::iter::empty()).expect("parse should succeed");
    assert_eq!(options.scenario, DEFAULT_SCENARIO);
    assert_eq!(options.live_bind, DEFAULT_LIVE_BIND);
    assert_eq!(options.deployment_mode, DEFAULT_DEPLOYMENT_MODE);
    assert!(options.with_llm);
    assert!(options.auto_play);
    assert!(!options.allow_debug_scenario);
    assert_eq!(options.generated_world_dir, "");
    assert_eq!(options.provider_lineage_store, "");
    assert_eq!(
        options.agent_decision_source,
        PROVIDER_BACKED_DECISION_SOURCE
    );
    assert_eq!(
        options.agent_provider_backend,
        LOCAL_BRIDGE_PROVIDER_BACKEND
    );
    assert_eq!(options.agent_provider_contract, WORLDSIM_PROVIDER_CONTRACT);
    assert_eq!(
        options.agent_provider_transport,
        LOOPBACK_HTTP_PROVIDER_TRANSPORT
    );
    assert_eq!(options.agent_provider_url, DEFAULT_AGENT_PROVIDER_URL);
    assert_eq!(options.agent_provider_auth_token, "");
    assert_eq!(
        options.agent_provider_profile,
        DEFAULT_AGENT_PROVIDER_PROFILE
    );
    assert_eq!(
        options.agent_execution_lane,
        ProviderExecutionMode::HeadlessAgent
    );
    assert_eq!(
        options.agent_provider_connect_timeout_ms,
        DEFAULT_AGENT_PROVIDER_CONNECT_TIMEOUT_MS
    );
    assert!(options.open_browser);
    assert_eq!(options.viewer_static_dir, "web");
    assert!(!options.managed_local);
    assert!(!options.disable_managed_local);
    assert_eq!(options.chain_node_id, None);
    assert_eq!(options.chain_world_id, None);
}

#[test]
fn parse_options_supports_no_auto_play() {
    let options = parse_options(["--no-auto-play"].into_iter()).expect("parse should succeed");
    assert!(!options.auto_play);
}

#[test]
fn parse_options_accepts_generated_world_dir() {
    let root = make_generated_world_fixture("launcher_generated_world");
    let options = parse_options(
        [
            "--generated-world-dir",
            root.to_str().expect("utf8 temp path"),
            "--no-open-browser",
        ]
        .into_iter(),
    )
    .expect("generated world dir");
    assert_eq!(options.generated_world_dir, root.to_string_lossy());
    assert_eq!(options.scenario, "");
    fs::remove_dir_all(root).expect("cleanup generated world fixture");
}

#[test]
fn parse_options_rejects_generated_world_dir_with_scenario() {
    let root = make_generated_world_fixture("launcher_generated_world_scenario");
    let err = parse_options(
        [
            "--scenario",
            "minimal",
            "--generated-world-dir",
            root.to_str().expect("utf8 temp path"),
        ]
        .into_iter(),
    )
    .expect_err("generated world dir conflicts with scenario");
    assert!(err.contains("cannot be combined"));
    fs::remove_dir_all(root).expect("cleanup generated world fixture");
}

#[test]
fn parse_options_rejects_llm_bootstrap_without_debug_opt_in() {
    for scenario in [
        "llm_bootstrap",
        "llm-bootstrap",
        "llm",
        " LLM-BOOTSTRAP ",
        "\tLlM\n",
    ] {
        let err = parse_options(["--scenario", scenario].into_iter())
            .expect_err("every debug scenario alias should require opt-in");
        assert!(err.contains("seeded debug/LLM scenario"));
        assert!(err.contains("--allow-debug-scenario"));
    }
}

#[test]
fn parse_options_accepts_llm_bootstrap_with_debug_opt_in() {
    for scenario in [
        "llm_bootstrap",
        "llm-bootstrap",
        "llm",
        " LLM-BOOTSTRAP ",
        "\tLlM\n",
    ] {
        let options = parse_options(["--scenario", scenario, "--allow-debug-scenario"].into_iter())
            .expect("debug scenario opt-in");
        assert_eq!(options.scenario, scenario.trim());
        assert!(options.allow_debug_scenario);
    }
}

#[test]
fn parse_options_accepts_remote_https_provider_transport() {
    let options = parse_options(
        [
            "--with-llm",
            "--agent-decision-source",
            "provider_backed",
            "--agent-provider-backend",
            "provider_local_bridge",
            "--agent-provider-contract",
            "worldsim_provider_v1",
            "--agent-provider-transport",
            "remote_https",
            "--agent-provider-url",
            "https://provider.example",
            "--agent-provider-auth-token",
            "secret-token",
            "--agent-provider-connect-timeout-ms",
            "3000",
            "--agent-provider-profile",
            "oasis7_p0_low_freq_npc",
            "--agent-execution-lane",
            "player_parity",
        ]
        .into_iter(),
    )
    .expect("parse should succeed");

    assert_eq!(options.agent_provider_transport, "remote_https");
    assert_eq!(options.agent_provider_url, "https://provider.example");
}

#[test]
fn parse_options_accepts_local_mock_provider_backend() {
    let options = parse_options(
        [
            "--with-llm",
            "--agent-decision-source",
            "provider_backed",
            "--agent-provider-backend",
            "provider_local_mock",
            "--agent-provider-contract",
            "worldsim_provider_v1",
            "--agent-provider-transport",
            "loopback_http",
            "--agent-provider-url",
            "http://127.0.0.1:5841",
            "--agent-provider-connect-timeout-ms",
            "3000",
            "--agent-provider-profile",
            "oasis7_p0_low_freq_npc",
        ]
        .into_iter(),
    )
    .expect("parse should succeed");

    assert_eq!(options.agent_provider_backend, LOCAL_MOCK_PROVIDER_BACKEND);
    assert_eq!(
        options.agent_provider_transport,
        LOOPBACK_HTTP_PROVIDER_TRANSPORT
    );
    assert_eq!(options.agent_provider_url, DEFAULT_AGENT_PROVIDER_URL);
}

#[test]
fn parse_options_accepts_chain_disable() {
    let options = parse_options(["--chain-disable"].into_iter()).expect("parse should succeed");
    assert!(options.disable_managed_local);
}

#[test]
fn parse_options_rejects_retired_provider_alias_values() {
    for alias in ["agent_direct_connect", "provider_loopback_http"] {
        for flag in [
            "--agent-decision-source",
            "--agent-provider-backend",
            "--agent-provider-contract",
            "--agent-provider-transport",
        ] {
            let error = parse_options([flag, alias].into_iter()).unwrap_err();
            assert!(error.contains(flag) && error.contains(alias), "{error}");
        }
        let error = parse_options(
            [
                "--agent-decision-source",
                "builtin_llm",
                "--agent-provider-transport",
                alias,
            ]
            .into_iter(),
        )
        .unwrap_err();
        assert!(error.contains(alias), "{error}");
    }
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "Test fixture construction intentionally starts from canonical defaults before overriding scenario-specific fields."
)]
fn builtin_viewer_live_env_applies_default_llm_timeout_when_parent_is_unset() {
    let mut options = CliOptions::default();
    options.agent_decision_source = BUILTIN_LLM_DECISION_SOURCE.to_string();
    let mut command = Command::new("echo");

    apply_viewer_live_env_overrides(&mut command, &options, false, false);

    assert_eq!(
        command_env_value(&command, LLM_TIMEOUT_MS_ENV),
        Some(Some("30000".to_string()))
    );
    assert_eq!(DEFAULT_INTERACTIVE_LLM_TIMEOUT_MS, 30_000);
    assert_eq!(
        command_env_value(&command, VIEWER_AGENT_DECISION_SOURCE_ENV),
        Some(None)
    );
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "Test fixture construction intentionally starts from canonical defaults before overriding scenario-specific fields."
)]
fn builtin_viewer_live_env_preserves_explicit_parent_llm_timeout() {
    let mut options = CliOptions::default();
    options.agent_decision_source = BUILTIN_LLM_DECISION_SOURCE.to_string();
    let mut command = Command::new("echo");

    apply_viewer_live_env_overrides(&mut command, &options, true, false);

    assert_eq!(command_env_value(&command, LLM_TIMEOUT_MS_ENV), None);
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "Test fixture construction intentionally starts from canonical defaults before overriding scenario-specific fields."
)]
fn builtin_viewer_live_env_skips_default_llm_timeout_when_repo_config_exists() {
    let mut options = CliOptions::default();
    options.agent_decision_source = BUILTIN_LLM_DECISION_SOURCE.to_string();
    let mut command = Command::new("echo");

    apply_viewer_live_env_overrides(&mut command, &options, false, true);

    assert_eq!(command_env_value(&command, LLM_TIMEOUT_MS_ENV), None);
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "Test fixture construction intentionally starts from canonical defaults before overriding scenario-specific fields."
)]
fn provider_backed_viewer_live_env_sets_provider_specific_overrides_without_builtin_llm_timeout() {
    let mut options = CliOptions::default();
    options.agent_decision_source = PROVIDER_BACKED_DECISION_SOURCE.to_string();
    options.agent_provider_backend = LOCAL_BRIDGE_PROVIDER_BACKEND.to_string();
    options.agent_provider_contract = WORLDSIM_PROVIDER_CONTRACT.to_string();
    options.agent_provider_transport = LOOPBACK_HTTP_PROVIDER_TRANSPORT.to_string();
    options.agent_provider_url = "http://127.0.0.1:5841".to_string();
    options.agent_provider_auth_token = "secret-token".to_string();
    options.agent_provider_connect_timeout_ms = 3000;
    options.agent_provider_profile = "oasis7_p0_low_freq_npc".to_string();
    options.agent_execution_lane = ProviderExecutionMode::PlayerParity;
    let mut command = Command::new("echo");

    apply_viewer_live_env_overrides(&mut command, &options, false, false);

    assert_eq!(command_env_value(&command, LLM_TIMEOUT_MS_ENV), None);
    assert_eq!(
        command_env_value(&command, VIEWER_AGENT_DECISION_SOURCE_ENV),
        Some(Some(PROVIDER_BACKED_DECISION_SOURCE.to_string()))
    );
    assert_eq!(
        command_env_value(&command, VIEWER_AGENT_PROVIDER_BACKEND_ENV),
        Some(Some(LOCAL_BRIDGE_PROVIDER_BACKEND.to_string()))
    );
    assert_eq!(
        command_env_value(&command, VIEWER_AGENT_PROVIDER_CONTRACT_ENV),
        Some(Some(WORLDSIM_PROVIDER_CONTRACT.to_string()))
    );
    assert_eq!(
        command_env_value(&command, VIEWER_AGENT_PROVIDER_TRANSPORT_ENV),
        Some(Some(LOOPBACK_HTTP_PROVIDER_TRANSPORT.to_string()))
    );
    assert_eq!(
        command_env_value(&command, VIEWER_AGENT_PROVIDER_URL_ENV),
        Some(Some("http://127.0.0.1:5841".to_string()))
    );
    assert_eq!(
        command_env_value(&command, VIEWER_AGENT_PROVIDER_AUTH_TOKEN_ENV),
        Some(Some("secret-token".to_string()))
    );
    assert_eq!(
        command_env_value(&command, VIEWER_AGENT_PROVIDER_CONNECT_TIMEOUT_MS_ENV),
        Some(Some("3000".to_string()))
    );
    assert_eq!(
        command_env_value(&command, VIEWER_AGENT_PROVIDER_DECISION_TIMEOUT_MS_ENV),
        Some(Some("3000".to_string()))
    );
    assert_eq!(
        command_env_value(&command, VIEWER_AGENT_PROVIDER_PROFILE_ENV),
        Some(Some("oasis7_p0_low_freq_npc".to_string()))
    );
    assert_eq!(
        command_env_value(&command, VIEWER_AGENT_EXECUTION_LANE_ENV),
        Some(Some(
            ProviderExecutionMode::PlayerParity.as_str().to_string()
        ))
    );
    assert_eq!(
        command_env_value(&command, VIEWER_AGENT_PROVIDER_MODE_ENV),
        Some(None)
    );
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "Test fixture construction intentionally starts from canonical defaults before overriding scenario-specific fields."
)]
fn provider_backed_viewer_live_env_preserves_local_mock_backend() {
    let mut options = CliOptions::default();
    options.agent_decision_source = PROVIDER_BACKED_DECISION_SOURCE.to_string();
    options.agent_provider_backend = LOCAL_MOCK_PROVIDER_BACKEND.to_string();
    options.agent_provider_contract = WORLDSIM_PROVIDER_CONTRACT.to_string();
    options.agent_provider_transport = LOOPBACK_HTTP_PROVIDER_TRANSPORT.to_string();
    options.agent_provider_url = "http://127.0.0.1:5841".to_string();
    let mut command = Command::new("echo");

    apply_viewer_live_env_overrides(&mut command, &options, false, false);

    assert_eq!(
        command_env_value(&command, VIEWER_AGENT_DECISION_SOURCE_ENV),
        Some(Some(PROVIDER_BACKED_DECISION_SOURCE.to_string()))
    );
    assert_eq!(
        command_env_value(&command, VIEWER_AGENT_PROVIDER_BACKEND_ENV),
        Some(Some(LOCAL_MOCK_PROVIDER_BACKEND.to_string()))
    );
}

#[test]
fn build_gateway_command_wires_agent_chat_echo_flag_from_env() {
    if !crate::hosted_test_env::run(&[(
        "OASIS7_RUNTIME_AGENT_CHAT_ECHO",
        std::ffi::OsStr::new("1"),
    )]) {
        return;
    }
    let command =
        build_gateway_command(Path::new("/bin/echo"), &CliOptions::default(), false, false);
    let args: Vec<String> = command
        .get_args()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    assert!(args.iter().any(|arg| arg == "--agent-chat-echo"));
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "Test fixture construction intentionally starts from canonical defaults before overriding scenario-specific fields."
)]
fn build_gateway_command_wires_auto_play_flags() {
    if !crate::hosted_test_env::with_issuer(None) {
        return;
    }
    let options = CliOptions::default();
    let command = build_gateway_command(Path::new("/bin/echo"), &options, false, false);
    assert!(command.get_args().any(|arg| arg == "--auto-play"));

    let mut options = CliOptions::default();
    options.auto_play = false;
    let command = build_gateway_command(Path::new("/bin/echo"), &options, false, false);
    assert!(command.get_args().any(|arg| arg == "--no-auto-play"));
    assert!(!command.get_args().any(|arg| arg == "--auto-play"));
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "Test fixture construction intentionally starts from canonical defaults before overriding scenario-specific fields."
)]
fn build_gateway_command_wires_debug_scenario_opt_in() {
    if !crate::hosted_test_env::with_issuer(None) {
        return;
    }
    let mut options = CliOptions::default();
    options.scenario = "llm_bootstrap".to_string();
    options.allow_debug_scenario = true;
    let command = build_gateway_command(Path::new("/bin/echo"), &options, false, false);
    let args: Vec<String> = command
        .get_args()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    assert!(args.iter().any(|arg| arg == "llm_bootstrap"));
    assert!(args.iter().any(|arg| arg == "--allow-debug-scenario"));
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "Test fixture construction intentionally starts from canonical defaults before overriding scenario-specific fields."
)]
fn build_gateway_command_wires_generated_world_dir() {
    if !crate::hosted_test_env::with_issuer(None) {
        return;
    }
    let mut options = CliOptions::default();
    options.generated_world_dir = "output/public-testnet/generated-world".to_string();
    let command = build_gateway_command(Path::new("/bin/echo"), &options, false, false);
    let args: Vec<String> = command
        .get_args()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    assert!(args.iter().any(|arg| arg == "--generated-world-dir"));
    assert!(
        args.iter()
            .any(|arg| arg == "output/public-testnet/generated-world")
    );
    assert!(!args.iter().any(|arg| arg == DEFAULT_SCENARIO));
}

#[test]
fn build_gateway_command_skips_default_llm_timeout_when_repo_config_exists() {
    if !crate::hosted_test_env::with_issuer(None) {
        return;
    }
    let options = CliOptions::default();
    let command = build_gateway_command(Path::new("/bin/echo"), &options, false, true);
    let args: Vec<String> = command
        .get_args()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();

    assert!(args.contains(&"--llm".to_string()));
    assert_eq!(command_env_value(&command, LLM_TIMEOUT_MS_ENV), None);
}

#[test]
fn parse_options_rejects_unknown_deployment_mode() {
    let err = parse_options(["--deployment-mode", "invalid"].into_iter())
        .expect_err("invalid deployment mode should fail");
    assert!(err.contains("hosted_public_join"));
}

#[test]
fn parse_options_rejects_trusted_local_playtest_without_explicit_allow() {
    let err = parse_options(["--deployment-mode", "trusted_local_only"].into_iter())
        .expect_err("trusted local playtest should require an explicit local flag");
    assert!(err.contains("trusted_local_only"));
    assert!(err.contains("hosted_public_join"));
}

#[test]
fn parse_options_accepts_trusted_local_playtest_with_explicit_allow() {
    let options = parse_options(
        [
            "--deployment-mode",
            "trusted_local_only",
            "--allow-trusted-local-playtest",
        ]
        .into_iter(),
    )
    .expect("explicit local playtest flag should allow trusted local mode");
    assert_eq!(options.deployment_mode, "trusted_local_only");
    assert!(options.allow_trusted_local_playtest);
    assert!(!options.managed_local);
}

#[test]
fn parse_options_rejects_retired_writer_and_bootstrap_arguments() {
    for flag in [
        "--chain-enable",
        "--chain-execution-world-dir",
        "--chain-status-bind",
        "--chain-node-role",
        "--chain-local-standalone-test",
        "--local-test-provider-authority",
        "--local-test-provider-wasm",
        "--local-test-provider-metadata",
        "--local-test-provider-finality-block-hash",
        "--local-test-provider-session-mode",
        "--provider-bootstrap-authority",
    ] {
        let error = parse_options([flag].into_iter()).unwrap_err();
        assert!(error.contains(flag) && error.contains("configure the World Service separately"));
    }
}

#[test]
fn parse_options_preserves_valid_managed_node_id_and_rejects_unsafe_components() {
    let options = parse_options(
        [
            "--chain-node-id",
            "local-node",
            "--chain-world-id",
            "local-world",
        ]
        .into_iter(),
    )
    .unwrap();
    assert_eq!(options.chain_node_id.as_deref(), Some("local-node"));
    assert_eq!(options.chain_world_id.as_deref(), Some("local-world"));
    for node in [
        "",
        "..",
        "../node",
        "node/child",
        " node",
        "--chain-disable",
    ] {
        assert!(parse_options(["--chain-node-id", node].into_iter()).is_err());
    }
}

#[test]
fn parse_options_rejects_removed_chain_link_policy() {
    for mode in ["enforcing", "shadow"] {
        let err = parse_options(["--chain-link-policy", mode].into_iter())
            .expect_err("retired chain-link policy option must be rejected");
        assert_eq!(
            err,
            "--chain-link-policy is no longer accepted by Launcher; configure the World Service separately"
        );
    }
}

#[test]
fn parse_options_rejects_unknown_option() {
    let err = parse_options(["--unknown"].into_iter()).expect_err("should fail");
    assert!(err.contains("unknown option"));
}

#[test]
fn parse_options_rejects_retired_agent_provider_mode_flag() {
    for value in ["agent_direct_connect", "provider_backed"] {
        let error = parse_options(["--agent-provider-mode", value].into_iter()).unwrap_err();
        assert_eq!(error, "unknown option: --agent-provider-mode");
    }
}

#[test]
fn parse_options_rejects_invalid_provider_execution_lane() {
    let err = parse_options(
        [
            "--with-llm",
            "--agent-decision-source",
            "provider_backed",
            "--agent-execution-lane",
            "gpu_only",
        ]
        .into_iter(),
    )
    .expect_err("should fail");
    assert!(err.contains("player_parity"));
    assert!(err.contains("headless_agent"));
}

#[test]
fn parse_options_rejects_missing_value() {
    let err = parse_options(["--viewer-port"].into_iter()).expect_err("should fail");
    assert!(err.contains("requires a value"));
}

#[test]
fn query_runtime_bound_players_reads_snapshot_bindings() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind probe mock");
    let addr = listener.local_addr().expect("local addr");
    let handle = thread::spawn(move || {
        let (stream, _) = listener.accept().expect("accept");
        let reader_stream = stream.try_clone().expect("clone stream");
        let mut reader = BufReader::new(reader_stream);
        let mut writer = BufWriter::new(stream);

        let mut raw_hello = String::new();
        reader.read_line(&mut raw_hello).expect("read hello");
        let hello_request: ViewerRequest =
            serde_json::from_str(raw_hello.trim_end()).expect("decode hello request");
        assert!(matches!(
            hello_request,
            ViewerRequest::Hello {
                version: VIEWER_PROTOCOL_VERSION,
                ..
            }
        ));
        serde_json::to_writer(
            &mut writer,
            &ViewerResponse::HelloAck {
                server: "oasis7".to_string(),
                version: VIEWER_PROTOCOL_VERSION,
                min_version: 1,
                max_version: VIEWER_PROTOCOL_VERSION,
                capabilities: Vec::new(),
                world_id: "test-world".to_string(),
                control_profile: oasis7_client_api::viewer_protocol::ViewerControlProfile::Playback,
                authority_epoch: None,
            },
        )
        .expect("write hello ack");
        writer.write_all(b"\n").expect("write newline");
        writer.flush().expect("flush hello ack");

        let mut snapshot_line = String::new();
        reader
            .read_line(&mut snapshot_line)
            .expect("read snapshot request");
        let snapshot_request: ViewerRequest =
            serde_json::from_str(snapshot_line.trim_end()).expect("decode snapshot request");
        assert!(matches!(snapshot_request, ViewerRequest::RequestSnapshot));

        // This client reads only the published binding projection, not an executable WorldModel.
        let snapshot = serde_json::json!({
            "model": {
                "agent_player_bindings": {"agent-1": "player-a", "agent-2": "player-b"}
            }
        });
        serde_json::to_writer(&mut writer, &ViewerResponse::Snapshot { snapshot })
            .expect("write snapshot");
        writer.write_all(b"\n").expect("write newline");
        writer.flush().expect("flush snapshot");
    });

    let players = query_runtime_bound_players(format!("{addr}").as_str()).expect("query players");
    assert!(players.contains("player-a"));
    assert!(players.contains("player-b"));
    assert_eq!(players.len(), 2);
    handle.join().expect("join mock server");
}

#[cfg(unix)]
#[test]
fn service_gateway_must_be_a_regular_file_instead_of_a_link() {
    use super::runtime_paths::validate_gateway_binary;
    let root = make_temp_dir("service_gateway");
    let bin = root.join("gateway");
    assert!(validate_gateway_binary(bin.clone()).is_err());
    assert!(validate_gateway_binary(root.clone()).is_err());
    fs::write(&bin, b"fixture").unwrap();
    assert_eq!(validate_gateway_binary(bin.clone()).unwrap(), bin);
    let link = root.join("link");
    std::os::unix::fs::symlink(&bin, &link).unwrap();
    assert!(validate_gateway_binary(link).is_err());
    fs::remove_dir_all(root).unwrap();
}
