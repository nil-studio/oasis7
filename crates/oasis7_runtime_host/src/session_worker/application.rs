use std::path::PathBuf;
use std::process;

use super::world_service_bootstrap::{GameReader, Service, ServiceOptions, parse_socket_addr};
use crate::viewer::{
    ViewerLiveDecisionMode, ViewerRuntimeLiveServer, ViewerRuntimeLiveServerConfig,
    ViewerRuntimeLiveServerError,
};
use crate::web_session::WebListener;
use oasis7_observability::init_tracing;
use oasis7_observability::resolve_trace_session_id;
use oasis7_runtime::MajorWorldEventVisibilityPermission;
use tracing::{error, info};

const DEFAULT_BIND: &str = "127.0.0.1:5023";
const DEFAULT_WEB_BIND: &str = "127.0.0.1:5011";
const DEFAULT_DEPLOYMENT_MODE: &str = if super::VIEWER_BUILD.hosted_only() {
    "hosted_public_join"
} else {
    "trusted_local_only"
};
const REMOVAL_HINT: &str = "embedded node flags were removed from oasis7_session_worker; use oasis7_chain_runtime separately for node operations";
const RUNTIME_ALIAS_REMOVAL_HINT: &str = "`--runtime-world` was removed; oasis7_session_worker is runtime/world only, start without this flag";

#[derive(Debug, Clone, PartialEq, Eq)]
struct CliOptions {
    bind_addr: String,
    web_bind_addr: Option<String>,
    game_api_read: bool,
    llm_mode: bool,
    deployment_mode: String,
    auto_play: bool,
    agent_chat_echo: bool,
    major_world_event_visibility: MajorWorldEventVisibilityPermission,
    provider_lineage_store: Option<PathBuf>,
}

impl Default for CliOptions {
    fn default() -> Self {
        Self {
            bind_addr: DEFAULT_BIND.to_string(),
            web_bind_addr: Some(DEFAULT_WEB_BIND.to_string()),
            game_api_read: false,
            llm_mode: true,
            deployment_mode: DEFAULT_DEPLOYMENT_MODE.to_string(),
            auto_play: true,
            agent_chat_echo: crate::viewer::runtime_agent_chat_echo_enabled_from_env(),
            major_world_event_visibility: MajorWorldEventVisibilityPermission::Unknown,
            provider_lineage_store: None,
        }
    }
}

pub(super) fn run_cli(raw_args: &[String], command: &str) {
    init_tracing("oasis7_session_worker");
    if raw_args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print_help(command);
        return;
    }

    let options = match parse_options(raw_args.iter().map(String::as_str)) {
        Ok(options) => options,
        Err(err) => {
            error!(error = %err, "failed to parse viewer live options");
            print_help(command);
            process::exit(1);
        }
    };

    if let Err(reason) = validate_mode(&options) {
        eprintln!("{reason}");
        process::exit(64);
    }
    if let Err(reason) = super::watch_launcher() {
        eprintln!("{reason}");
        process::exit(64);
    }
    if let Err(err) = run_viewer(options) {
        error!(error = %err, "authenticated session failed");
        process::exit(1);
    }
}

fn validate_mode(options: &CliOptions) -> Result<(), String> {
    validate_access(options, super::VIEWER_BUILD)
}

fn validate_access(options: &CliOptions, build: super::ViewerBuild) -> Result<(), String> {
    let hosted = options.deployment_mode == "hosted_public_join";
    if build.hosted_only() && !hosted {
        return Err("hosted builds require hosted_public_join service sessions".into());
    }
    if hosted {
        return Ok(());
    }
    for addr in std::iter::once(&options.bind_addr).chain(options.web_bind_addr.iter()) {
        if !parse_socket_addr(addr, "local listener")?
            .ip()
            .is_loopback()
        {
            return Err("trusted_local_only requires loopback IP listeners".into());
        }
    }
    Ok(())
}

fn run_viewer(options: CliOptions) -> Result<(), String> {
    let trace_session_id = resolve_trace_session_id("oasis7_session_worker");
    info!(
        trace_session_id = %trace_session_id,
        bind_addr = %options.bind_addr,
        web_bind_addr = ?options.web_bind_addr,
        llm_mode = options.llm_mode,
        deployment_mode = %options.deployment_mode,
        auto_play = options.auto_play,
        agent_chat_echo = options.agent_chat_echo,
        major_world_event_visibility = ?options.major_world_event_visibility,
        provider_lineage_store = ?options.provider_lineage_store,
        "starting viewer live runtime"
    );
    let (server, game_read_client) = initialize_viewer_server(&options)?;
    let web = if let Some(bind) = options.web_bind_addr {
        let listener = WebListener::new(bind);
        Some(match game_read_client {
            Some(client) => listener.with_game_read_api(client)?,
            None => listener,
        })
    } else {
        None
    };
    server.run_with_web(web).map_err(viewer_start_error)
}

fn viewer_start_error(error: ViewerRuntimeLiveServerError) -> String {
    format!("session failed: {error:?}")
}

fn initialize_viewer_server(
    options: &CliOptions,
) -> Result<(ViewerRuntimeLiveServer, Option<GameReader>), String> {
    let config = ViewerRuntimeLiveServerConfig::formal_release_default()
        .with_bind_addr(options.bind_addr.clone())
        .with_hosted_public_join_mode(options.deployment_mode == "hosted_public_join")
        .with_auto_play_on_connect(options.auto_play)
        .with_agent_chat_echo_enabled(options.agent_chat_echo)
        .with_major_world_event_visibility(options.major_world_event_visibility)
        .with_decision_mode(if options.llm_mode {
            ViewerLiveDecisionMode::Llm
        } else {
            ViewerLiveDecisionMode::Script
        });
    let config = if let Some(provider_lineage_store) = options.provider_lineage_store.as_ref() {
        config.with_provider_lineage_store(provider_lineage_store.clone())
    } else {
        config
    };
    let service = ServiceOptions {
        generated_world: config.generated_world_dir.is_some(),
        game_api_read: options.game_api_read,
    }
    .load()?;
    let (config, game_read_client) = bind_viewer_service(config, service);
    let server = ViewerRuntimeLiveServer::new(config).map_err(viewer_start_error)?;
    Ok((server, game_read_client))
}

fn bind_viewer_service(
    mut config: ViewerRuntimeLiveServerConfig,
    service: Service,
) -> (ViewerRuntimeLiveServerConfig, Option<GameReader>) {
    // The expected service identity is the only Agent world identity in this lane.
    // Actual remote identity still must authenticate against it on every read.
    config.world_id = service.config.expected_world.world_id.clone();
    config.world_service = Some(service.config);
    config.world_service_agent_signer = service.agent_signer;
    (config, service.game_reader)
}

fn parse_options<'a>(args: impl Iterator<Item = &'a str>) -> Result<CliOptions, String> {
    let mut options = CliOptions::default();
    let mut iter = args;

    while let Some(arg) = iter.next() {
        match arg {
            "--bind" => {
                options.bind_addr = parse_required_value(&mut iter, "--bind")?;
            }
            "--web-bind" => {
                options.web_bind_addr = Some(parse_required_value(&mut iter, "--web-bind")?);
            }
            "--no-web-bind" => {
                options.web_bind_addr = None;
            }
            "--game-api-read" => {
                options.game_api_read = true;
            }
            "--llm" => {
                options.llm_mode = true;
            }
            "--no-llm" => {
                options.llm_mode = false;
            }
            "--deployment-mode" => {
                let raw = parse_required_value(&mut iter, "--deployment-mode")?;
                options.deployment_mode = parse_deployment_mode(raw.as_str())?.to_string();
            }
            "--auto-play" => {
                options.auto_play = true;
            }
            "--no-auto-play" => {
                options.auto_play = false;
            }
            "--agent-chat-echo" => {
                options.agent_chat_echo = true;
            }
            "--major-world-event-visibility" => {
                let raw = parse_required_value(&mut iter, "--major-world-event-visibility")?;
                options.major_world_event_visibility =
                    MajorWorldEventVisibilityPermission::parse_cli_flag(raw.as_str())?;
            }
            "--provider-lineage-store" => {
                options.provider_lineage_store = Some(PathBuf::from(parse_required_value(
                    &mut iter,
                    "--provider-lineage-store",
                )?));
            }
            "--runtime-world" => {
                return Err(RUNTIME_ALIAS_REMOVAL_HINT.to_string());
            }
            "--no-runtime-world" => {
                return Err(
                    "`--no-runtime-world` is no longer supported: oasis7_session_worker is runtime-only"
                        .to_string(),
                );
            }
            "--release-config" => {
                return Err(format!("`{arg}` is no longer supported: {REMOVAL_HINT}"));
            }
            "--topology" | "--no-node" | "--viewer-no-consensus-gate" => {
                return Err(format!("`{arg}` is no longer supported: {REMOVAL_HINT}"));
            }
            _ if arg.starts_with("--node-")
                || arg.starts_with("--triad-")
                || arg.starts_with("--reward-runtime-") =>
            {
                return Err(format!("`{arg}` is no longer supported: {REMOVAL_HINT}"));
            }
            _ => {
                return Err(format!("unknown option: {arg}"));
            }
        }
    }

    parse_socket_addr(options.bind_addr.as_str(), "--bind")?;
    if options.game_api_read && options.web_bind_addr.is_none() {
        return Err("--game-api-read requires --web-bind".into());
    }
    if let Some(web_bind_addr) = options.web_bind_addr.as_deref() {
        parse_socket_addr(web_bind_addr, "--web-bind")?;
    }
    let _ = parse_deployment_mode(options.deployment_mode.as_str())?;

    Ok(options)
}

fn parse_deployment_mode(raw: &str) -> Result<&'static str, String> {
    match raw.trim() {
        "trusted_local_only" => Ok("trusted_local_only"),
        "hosted_public_join" => Ok("hosted_public_join"),
        _ => Err(format!(
            "--deployment-mode must be one of trusted_local_only|hosted_public_join, got `{}`",
            raw.trim()
        )),
    }
}

fn parse_required_value<'a, I>(iter: &mut I, flag: &str) -> Result<String, String>
where
    I: Iterator<Item = &'a str>,
{
    let Some(value) = iter.next() else {
        return Err(format!("{flag} requires a value"));
    };
    let value = value.trim();
    if value.is_empty() {
        return Err(format!("{flag} requires a non-empty value"));
    }
    Ok(value.to_string())
}

fn print_help(command: &str) {
    let service_help = if super::VIEWER_BUILD.hosted_only() {
        "ECS hosted Viewer requires authenticated World Service. Local worlds are unavailable."
    } else {
        "Connects exclusively to an authenticated World Service (offline diagnostics retired)."
    };
    println!(
        "Usage: {command} [options]\n\n\
Launcher keeps the supervision pipe open for this authenticated World Service session.\n\n\
Options:\n\
  --bind <host:port>        viewer live server bind (default: {DEFAULT_BIND})\n\
  --web-bind <host:port>    direct WebSocket listener bind (default: {DEFAULT_WEB_BIND})\n\
  --no-web-bind             disable direct WebSocket listener\n\
  --game-api-read           enable loopback signed Game API reads (requires World Service)\n\
  --llm                     enable llm mode (default; required for gameplay)\n\
  --no-llm                  disable llm mode (observer/debug only; gameplay blocked)\n\
  --deployment-mode <mode>  trusted_local_only|hosted_public_join (default: {DEFAULT_DEPLOYMENT_MODE})\n\
  --auto-play               display synchronized service progress automatically\n\
  --no-auto-play            pause automatic playback (does not pause canonical service execution)\n\
  --agent-chat-echo         accept provider-backed local QA chat with an echo event\n\
  --major-world-event-visibility <policy> explicit audience policy: unknown|public|restricted|denied (default: unknown)\n\
  --provider-lineage-store <path> explicit durable provider lineage checkpoint (for session recovery)\n\
  -h, --help                show help\n\n\
World service environment (required for all sessions):\n\
  OASIS7_WORLD_SERVICE_ENDPOINT, OASIS7_WORLD_SERVICE_PUBLIC_KEY,\n\
  OASIS7_WORLD_SERVICE_WORLD_ID, OASIS7_WORLD_SERVICE_GENESIS_DIGEST,\n\
  OASIS7_WORLD_SERVICE_SCOPE, OASIS7_WORLD_SERVICE_READ_PRIVATE_KEY\n\
Agent writes additionally require both OASIS7_WORLD_SERVICE_AGENT_PRIVATE_KEY\n\
  and OASIS7_WORLD_SERVICE_AGENT_DELEGATION_GENERATION; read identity never grants Agent write authority.\n\
{service_help}\n\n\
Removed:\n\
  --release-config, --runtime-world, all --node-*, --topology, --triad-*, --reward-runtime-*, --no-node, --viewer-no-consensus-gate\n\
  -> use oasis7_chain_runtime separately for node operations"
    );
}

#[cfg(test)]
mod tests {
    use super::super::world_service_bootstrap::tests::service;
    use super::*;
    use oasis7_game_client::remote_world_service::WorldServiceAgentSignerConfig;

    #[test]
    fn service_identity_and_separate_agent_signer_are_assembled_without_node_configuration() {
        let signer = WorldServiceAgentSignerConfig {
            private_key_hex: hex::encode([8; 32]),
            delegation_generation: 2,
        };
        let service = ServiceOptions::default()
            .configure(Some(service()), Some(signer))
            .unwrap();
        let (config, reader) = bind_viewer_service(
            ViewerRuntimeLiveServerConfig::formal_release_default(),
            service,
        );
        assert!(reader.is_none());
        assert_eq!(config.world_id, "canonical-world");
        assert!(config.generated_world_dir.is_none());
        assert_ne!(
            config.world_service.as_ref().unwrap().read_private_key_hex,
            config
                .world_service_agent_signer
                .as_ref()
                .unwrap()
                .private_key_hex
        );
        assert_eq!(
            config
                .world_service_agent_signer
                .unwrap()
                .delegation_generation,
            2
        );
    }

    #[test]
    fn service_rejects_bootstrap_authority_before_reading_the_path() {
        let service = ServiceOptions {
            game_api_read: true,
            ..Default::default()
        }
        .configure(Some(service()), None)
        .unwrap();
        let (config, reader) = bind_viewer_service(
            ViewerRuntimeLiveServerConfig::formal_release_default(),
            service,
        );
        assert_eq!(
            config.world_service.as_ref(),
            Some(reader.as_ref().unwrap().config())
        );
        assert!(config.world_service_agent_signer.is_none());
        for removed in [
            "minimal",
            "asteroid_fragment",
            "llm_bootstrap",
            "wat",
            "--allow-debug-scenario",
            "--generated-world-dir",
            "--provider-bootstrap-authority",
        ] {
            let err = parse_options([removed, "/missing"].into_iter()).unwrap_err();
            assert_eq!(err, format!("unknown option: {removed}"));
        }
    }

    #[test]
    fn session_enforces_loopback_for_trusted_local() {
        let plain = CliOptions::default();
        validate_mode(&plain).unwrap();
        let mut public_bind = plain;
        public_bind.web_bind_addr = Some("[::]:8000".into());
        assert!(validate_mode(&public_bind).is_err());
        public_bind.web_bind_addr = None;
        public_bind.bind_addr = "0.0.0.0:9000".into();
        assert!(validate_mode(&public_bind).is_err());
    }

    #[test]
    fn only_hosted_service_sessions_can_bind_public_listeners() {
        use super::super::ViewerBuild;
        let mut options = CliOptions::default();
        assert!(validate_access(&options, ViewerBuild::HostedOnly).is_err());
        options.web_bind_addr = Some("[::]:8000".into());
        assert!(validate_mode(&options).is_err());
        options.web_bind_addr = None;
        options.bind_addr = "0.0.0.0:9000".into();
        assert!(validate_mode(&options).is_err());
        options.deployment_mode = "hosted_public_join".into();
        validate_mode(&options).unwrap();
        validate_access(&options, ViewerBuild::HostedOnly).unwrap();
    }

    #[test]
    fn parse_options_defaults() {
        let options = parse_options(std::iter::empty()).expect("defaults");
        assert_eq!(options.bind_addr, DEFAULT_BIND);
        assert_eq!(options.web_bind_addr.as_deref(), Some(DEFAULT_WEB_BIND));
        assert!(options.llm_mode);
        assert_eq!(options.deployment_mode, DEFAULT_DEPLOYMENT_MODE);
        assert_eq!(
            options.major_world_event_visibility,
            MajorWorldEventVisibilityPermission::Unknown
        );
        assert!(options.auto_play);
        assert_eq!(options.provider_lineage_store, None);
    }

    #[test]
    fn parse_options_reads_custom_values() {
        let options = parse_options(
            [
                "--bind",
                "127.0.0.1:6200",
                "--web-bind",
                "127.0.0.1:6300",
                "--llm",
                "--auto-play",
                "--agent-chat-echo",
                "--deployment-mode",
                "hosted_public_join",
                "--major-world-event-visibility",
                "restricted",
            ]
            .into_iter(),
        )
        .expect("custom values");
        assert_eq!(options.bind_addr, "127.0.0.1:6200");
        assert_eq!(options.web_bind_addr.as_deref(), Some("127.0.0.1:6300"));
        assert!(options.llm_mode);
        assert_eq!(options.deployment_mode, "hosted_public_join");
        assert!(options.auto_play);
        assert!(options.agent_chat_echo);
        assert_eq!(
            options.major_world_event_visibility,
            MajorWorldEventVisibilityPermission::Restricted
        );
        assert_eq!(options.provider_lineage_store, None);
    }

    #[test]
    fn parse_options_rejects_removed_chain_link_policy() {
        for mode in ["enforcing", "shadow"] {
            let err = parse_options(["--chain-link-policy", mode].into_iter())
                .expect_err("retired chain-link policy option must be rejected");
            assert_eq!(err, "unknown option: --chain-link-policy");
        }
    }

    #[test]
    fn parse_options_accepts_explicit_provider_lineage_store() {
        let path = PathBuf::from("/var/lib/oasis7/provider-lineage.json");
        let options = parse_options(
            [
                "--provider-lineage-store",
                path.to_str().expect("utf8 provider lineage path"),
            ]
            .into_iter(),
        )
        .expect("provider lineage store");
        assert_eq!(options.provider_lineage_store, Some(path));
    }

    #[test]
    fn parse_options_rejects_unknown_major_world_event_visibility() {
        let error = parse_options(["--major-world-event-visibility", "authenticated"].into_iter())
            .expect_err("implicit audience policy must fail");
        assert!(error.contains("unknown|public|restricted|denied"));
    }

    #[test]
    fn parse_options_supports_no_web_bind() {
        let options = parse_options(["--no-web-bind"].into_iter()).expect("no web bind");
        assert_eq!(options.web_bind_addr, None);
    }

    #[test]
    fn parse_options_requires_web_bridge_for_opt_in_game_reads() {
        assert!(!CliOptions::default().game_api_read);
        assert!(
            parse_options(["--game-api-read"].into_iter())
                .unwrap()
                .game_api_read
        );
        assert!(parse_options(["--game-api-read", "--no-web-bind"].into_iter()).is_err());
    }

    #[test]
    fn parse_options_supports_no_auto_play() {
        let options = parse_options(["--no-auto-play"].into_iter()).expect("no auto play");
        assert!(!options.auto_play);
    }

    #[test]
    fn parse_options_rejects_invalid_bind() {
        let err = parse_options(["--bind", "bad-bind"].into_iter()).expect_err("invalid bind");
        assert!(err.contains("--bind"));
    }

    #[test]
    fn parse_options_rejects_retired_node_sources_even_offline() {
        for flag in [
            "--chain-submit-bind",
            "--chain-status-bind",
            "--chain-execution-world-dir",
        ] {
            let err = parse_options([flag, "127.0.0.1:7123"].into_iter())
                .expect_err("node source must not be accepted");
            assert!(err.contains(flag));
        }
    }

    #[test]
    fn parse_options_rejects_invalid_deployment_mode() {
        let err = parse_options(["--deployment-mode", "invalid"].into_iter())
            .expect_err("invalid deployment mode");
        assert!(err.contains("--deployment-mode"));
    }

    #[test]
    fn parse_options_rejects_legacy_node_flags() {
        let err = parse_options(["--no-node"].into_iter()).expect_err("legacy flag should fail");
        assert!(err.contains("no longer supported"));
        assert!(err.contains("oasis7_chain_runtime"));
    }

    #[test]
    fn parse_options_rejects_legacy_node_prefix_flags() {
        let err = parse_options(["--node-id", "n1"].into_iter()).expect_err("node-id should fail");
        assert!(err.contains("no longer supported"));
        assert!(err.contains("oasis7_chain_runtime"));
    }

    #[test]
    fn parse_options_rejects_unknown_option() {
        let err = parse_options(["--wat"].into_iter()).expect_err("unknown option");
        assert!(err.contains("unknown option"));
    }

    #[test]
    fn parse_options_rejects_runtime_world_alias() {
        let err =
            parse_options(["--runtime-world"].into_iter()).expect_err("runtime alias should fail");
        assert!(err.contains("removed"));
        assert!(err.contains("runtime/world"));
    }

    #[test]
    fn parse_options_rejects_release_config_flag() {
        let err = parse_options(["--release-config", "legacy.toml"].into_iter()).expect_err("flag");
        assert!(err.contains("no longer supported"));
        assert!(err.contains("oasis7_chain_runtime"));
    }

    #[test]
    fn parse_options_rejects_no_runtime_world() {
        let err = parse_options(["--no-runtime-world"].into_iter()).expect_err("flag should fail");
        assert!(err.contains("no longer supported"));
        assert!(err.contains("runtime-only"));
    }
}
