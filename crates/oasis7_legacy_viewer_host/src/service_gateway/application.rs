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
use oasis7_runtime::ProviderBackedBootstrapAuthorityV1;
use oasis7_runtime_host::local_server_error::LocalServerError;
use oasis7_simulator::WorldScenario;
use tracing::{error, info};

const DEFAULT_SCENARIO_LABEL: &str = "formal_release_default";
const DEFAULT_BIND: &str = "127.0.0.1:5023";
const DEFAULT_WEB_BIND: &str = "127.0.0.1:5011";
const DEFAULT_DEPLOYMENT_MODE: &str = if super::VIEWER_BUILD.hosted_only() {
    "hosted_public_join"
} else {
    "trusted_local_only"
};
const REMOVAL_HINT: &str = "embedded node flags were removed from oasis7_service_gateway; use oasis7_chain_runtime separately for node operations";
const RUNTIME_ALIAS_REMOVAL_HINT: &str = "`--runtime-world` was removed; oasis7_service_gateway is runtime/world only, start without this flag";

#[derive(Debug, Clone, PartialEq, Eq)]
struct CliOptions {
    scenario: Option<WorldScenario>,
    debug_scenario: Option<DebugScenario>,
    bind_addr: String,
    web_bind_addr: Option<String>,
    game_api_read: bool,
    llm_mode: bool,
    deployment_mode: String,
    auto_play: bool,
    allow_debug_scenario: bool,
    agent_chat_echo: bool,
    major_world_event_visibility: MajorWorldEventVisibilityPermission,
    generated_world_dir: Option<PathBuf>,
    provider_lineage_store: Option<PathBuf>,
    provider_backed_bootstrap_authority_paths: Vec<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DebugScenario {
    SmelterAffordability,
    GovernanceVoteQuote,
}

impl DebugScenario {
    fn as_str(self) -> &'static str {
        match self {
            Self::SmelterAffordability => "smelter_affordability",
            Self::GovernanceVoteQuote => "governance_vote_quote",
        }
    }
}

impl Default for CliOptions {
    fn default() -> Self {
        Self {
            scenario: None,
            debug_scenario: None,
            bind_addr: DEFAULT_BIND.to_string(),
            web_bind_addr: Some(DEFAULT_WEB_BIND.to_string()),
            game_api_read: false,
            llm_mode: true,
            deployment_mode: DEFAULT_DEPLOYMENT_MODE.to_string(),
            auto_play: true,
            allow_debug_scenario: false,
            agent_chat_echo: crate::viewer::runtime_agent_chat_echo_enabled_from_env(),
            major_world_event_visibility: MajorWorldEventVisibilityPermission::Unknown,
            generated_world_dir: None,
            provider_lineage_store: None,
            provider_backed_bootstrap_authority_paths: Vec::new(),
        }
    }
}

pub(super) fn run_cli(raw_args: &[String], command: &str, diagnostic: bool) {
    init_tracing("oasis7_service_gateway");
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

    if let Err(reason) = validate_mode(&options, diagnostic) {
        eprintln!("{reason}");
        process::exit(64);
    }
    if let Err(err) = run_viewer(options) {
        error!(error = %err, "local server Viewer failed");
        process::exit(err.exit_code());
    }
}

fn validate_mode(options: &CliOptions, diagnostic: bool) -> Result<(), String> {
    validate_access(options, diagnostic, super::VIEWER_BUILD)
}

fn validate_access(
    options: &CliOptions,
    diagnostic: bool,
    build: super::ViewerBuild,
) -> Result<(), String> {
    let hosted = options.deployment_mode == "hosted_public_join";
    if build.hosted_only() && (diagnostic || !hosted) {
        return Err("hosted builds require hosted_public_join service sessions".into());
    }
    if diagnostic {
        if !options.allow_debug_scenario || options.game_api_read {
            return Err("diagnose requires --allow-debug-scenario without Game API access".into());
        }
    } else {
        if options.allow_debug_scenario
            || options.scenario.is_some()
            || options.generated_world_dir.is_some()
            || options.debug_scenario.is_some()
        {
            return Err("connect accepts only an authenticated World Service".into());
        }
        if hosted {
            return Ok(());
        }
    }
    for addr in std::iter::once(&options.bind_addr).chain(options.web_bind_addr.iter()) {
        if !parse_socket_addr(addr, "local listener")?
            .ip()
            .is_loopback()
        {
            return Err("diagnostics and trusted_local_only require loopback IP listeners".into());
        }
    }
    Ok(())
}

fn run_viewer(options: CliOptions) -> Result<(), LocalServerError> {
    let trace_session_id = resolve_trace_session_id("oasis7_service_gateway");
    info!(
        trace_session_id = %trace_session_id,
        bind_addr = %options.bind_addr,
        web_bind_addr = ?options.web_bind_addr,
        llm_mode = options.llm_mode,
        deployment_mode = %options.deployment_mode,
        auto_play = options.auto_play,
        allow_debug_scenario = options.allow_debug_scenario,
        agent_chat_echo = options.agent_chat_echo,
        major_world_event_visibility = ?options.major_world_event_visibility,
        generated_world_dir = ?options.generated_world_dir,
        provider_lineage_store = ?options.provider_lineage_store,
        provider_backed_bootstrap_authority_count = options.provider_backed_bootstrap_authority_paths.len(),
        scenario = %options
            .scenario
            .map(|value| value.as_str().to_string())
            .unwrap_or_else(|| DEFAULT_SCENARIO_LABEL.to_string()),
        debug_scenario = ?options.debug_scenario,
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

fn viewer_start_error(error: ViewerRuntimeLiveServerError) -> LocalServerError {
    match error {
        ViewerRuntimeLiveServerError::WorldWriterLock(reason) => {
            LocalServerError::WorldWriterLock(reason)
        }
        other => format!("failed to create runtime viewer server: {other:?}").into(),
    }
}

fn initialize_viewer_server(
    options: &CliOptions,
) -> Result<(ViewerRuntimeLiveServer, Option<GameReader>), LocalServerError> {
    let base_config = match options.debug_scenario {
        Some(DebugScenario::SmelterAffordability) => {
            ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal)
                .with_world_id("live-runtime-smelter-affordability")
        }
        Some(DebugScenario::GovernanceVoteQuote) => {
            ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal)
                .with_world_id("live-runtime-governance-vote-quote")
        }
        None => match options.scenario {
            Some(scenario) => ViewerRuntimeLiveServerConfig::new(scenario),
            None => ViewerRuntimeLiveServerConfig::formal_release_default(),
        },
    };
    let config = base_config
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
    let config = if let Some(generated_world_dir) = options.generated_world_dir.as_ref() {
        config.with_generated_world_dir(generated_world_dir.clone())
    } else {
        config
    };
    let config = if let Some(provider_lineage_store) = options.provider_lineage_store.as_ref() {
        config.with_provider_lineage_store(provider_lineage_store.clone())
    } else {
        config
    };
    let service = ServiceOptions {
        allow_debug_scenario: options.allow_debug_scenario,
        generated_world: config.generated_world_dir.is_some(),
        seeded_debug: options.debug_scenario.is_some(),
        game_api_read: options.game_api_read,
    }
    .load()?;
    if options.allow_debug_scenario && service.is_some() {
        return Err("isolated diagnostics reject World Service configuration".into());
    }
    let (config, game_read_client) = bind_viewer_service(config, service);
    let config = load_provider_bootstrap_authorities(
        config,
        &options.provider_backed_bootstrap_authority_paths,
    )?;
    let mut server = ViewerRuntimeLiveServer::new(config).map_err(viewer_start_error)?;
    // A service connection already excluded seeded scenarios above.
    if super::VIEWER_BUILD.hosted_only() {
        return Ok((server, game_read_client));
    }
    match options.debug_scenario {
        Some(DebugScenario::SmelterAffordability) => server
            .seed_smelter_affordability_debug_scenario()
            .map_err(|err| format!("failed to seed smelter affordability debug scenario: {err}"))?,
        Some(DebugScenario::GovernanceVoteQuote) => {
            server
                .seed_governance_vote_quote_debug_scenario()
                .map_err(|err| {
                    format!("failed to seed governance vote quote debug scenario: {err}")
                })?;
        }
        None => {}
    }
    Ok((server, game_read_client))
}

fn bind_viewer_service(
    mut config: ViewerRuntimeLiveServerConfig,
    service: Option<Service>,
) -> (ViewerRuntimeLiveServerConfig, Option<GameReader>) {
    let Some(service) = service else {
        return (config, None);
    };
    // The expected service identity is the only Agent world identity in this lane.
    // Actual remote identity still must authenticate against it on every read.
    config.world_id = service.config.expected_world.world_id.clone();
    config.world_service = Some(service.config);
    config.world_service_agent_signer = service.agent_signer;
    (config, service.game_reader)
}

fn load_provider_bootstrap_authorities(
    mut config: ViewerRuntimeLiveServerConfig,
    paths: &[PathBuf],
) -> Result<ViewerRuntimeLiveServerConfig, String> {
    if config.world_service.is_some() && !paths.is_empty() {
        return Err("--provider-bootstrap-authority requires isolated offline Viewer mode".into());
    }
    for path in paths {
        let bytes = std::fs::read(path).map_err(|error| {
            format!(
                "failed to read ProviderBacked authority bundle {}: {error}",
                path.display()
            )
        })?;
        let authority = serde_json::from_slice::<ProviderBackedBootstrapAuthorityV1>(&bytes)
            .map_err(|error| {
                format!(
                    "failed to decode ProviderBacked authority bundle {}: {error}",
                    path.display()
                )
            })?;
        config = config.with_provider_backed_bootstrap_authority(authority);
    }
    Ok(config)
}

fn parse_options<'a>(args: impl Iterator<Item = &'a str>) -> Result<CliOptions, String> {
    let mut options = CliOptions::default();
    let mut iter = args.peekable();
    let mut scenario_set = false;

    while let Some(arg) = iter.next() {
        if !arg.starts_with('-') {
            if scenario_set {
                return Err(format!("unexpected positional argument `{arg}`"));
            }
            if arg == "smelter_affordability" {
                options.scenario = None;
                options.debug_scenario = Some(DebugScenario::SmelterAffordability);
            } else if arg == "governance_vote_quote" {
                options.scenario = None;
                options.debug_scenario = Some(DebugScenario::GovernanceVoteQuote);
            } else {
                options.scenario = Some(parse_world_scenario(arg)?);
            }
            scenario_set = true;
            continue;
        }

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
            "--allow-debug-scenario" => {
                options.allow_debug_scenario = true;
            }
            "--agent-chat-echo" => {
                options.agent_chat_echo = true;
            }
            "--major-world-event-visibility" => {
                let raw = parse_required_value(&mut iter, "--major-world-event-visibility")?;
                options.major_world_event_visibility =
                    MajorWorldEventVisibilityPermission::parse_cli_flag(raw.as_str())?;
            }
            "--generated-world-dir" => {
                options.generated_world_dir = Some(PathBuf::from(parse_required_value(
                    &mut iter,
                    "--generated-world-dir",
                )?));
            }
            "--provider-lineage-store" => {
                options.provider_lineage_store = Some(PathBuf::from(parse_required_value(
                    &mut iter,
                    "--provider-lineage-store",
                )?));
            }
            "--provider-bootstrap-authority" => {
                options
                    .provider_backed_bootstrap_authority_paths
                    .push(PathBuf::from(parse_required_value(
                        &mut iter,
                        "--provider-bootstrap-authority",
                    )?));
            }
            "--runtime-world" => {
                return Err(RUNTIME_ALIAS_REMOVAL_HINT.to_string());
            }
            "--no-runtime-world" => {
                return Err(
                    "`--no-runtime-world` is no longer supported: oasis7_service_gateway is runtime-only"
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
    validate_generated_world_options(&options)?;
    validate_debug_scenario_guardrail(&options)?;

    Ok(options)
}

fn validate_generated_world_options(options: &CliOptions) -> Result<(), String> {
    let Some(generated_world_dir) = options.generated_world_dir.as_ref() else {
        return Ok(());
    };
    if options.scenario.is_some() {
        return Err(
            "`--generated-world-dir` cannot be combined with a positional scenario; generated map sidecar is the viewer world source"
                .to_string(),
        );
    }
    let sidecar_snapshot = generated_world_dir
        .join("generated-scenario-world")
        .join("snapshot.json");
    let sidecar_journal = generated_world_dir
        .join("generated-scenario-world")
        .join("journal.json");
    let provenance = generated_world_dir.join("world-generation-provenance.json");
    for required in [&sidecar_snapshot, &sidecar_journal, &provenance] {
        if !required.is_file() {
            return Err(format!(
                "`--generated-world-dir` is missing required file {}",
                required.display()
            ));
        }
    }
    Ok(())
}

fn validate_debug_scenario_guardrail(options: &CliOptions) -> Result<(), String> {
    if (matches!(options.scenario, Some(WorldScenario::LlmBootstrap))
        || options.debug_scenario.is_some())
        && !options.allow_debug_scenario
    {
        let scenario = options
            .debug_scenario
            .map(DebugScenario::as_str)
            .unwrap_or("llm_bootstrap");
        return Err(format!(
            "`{scenario}` is a seeded debug scenario, not a normal playtest or testnet entry; \
rerun with `--allow-debug-scenario` only for targeted diagnostics, or omit the scenario for the formal release default world"
        ));
    }
    Ok(())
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

fn parse_required_value<'a, I>(
    iter: &mut std::iter::Peekable<I>,
    flag: &str,
) -> Result<String, String>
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

fn parse_world_scenario(raw: &str) -> Result<WorldScenario, String> {
    let normalized = raw.trim();
    if normalized.is_empty() {
        return Err("scenario cannot be empty".to_string());
    }
    WorldScenario::parse(normalized).ok_or_else(|| {
        format!(
            "unknown scenario `{normalized}`; supported: {}",
            WorldScenario::variants().join(", ")
        )
    })
}

fn print_help(command: &str) {
    let offline_help = if super::VIEWER_BUILD.hosted_only() {
        "ECS hosted Viewer requires authenticated World Service. Offline diagnostics and local worlds are unavailable."
    } else {
        "Isolated offline diagnostics require --allow-debug-scenario."
    };
    println!(
        "Usage: {command} [scenario] [options]\n\n\
Starts a service session (connect) or an isolated loopback scenario (diagnose).\n\n\
Options:\n\
  [scenario]                world scenario (optional; default: {DEFAULT_SCENARIO_LABEL})\n\
  --bind <host:port>        viewer live server bind (default: {DEFAULT_BIND})\n\
  --web-bind <host:port>    direct WebSocket listener bind (default: {DEFAULT_WEB_BIND})\n\
  --no-web-bind             disable direct WebSocket listener\n\
  --game-api-read           enable loopback signed Game API reads (requires World Service)\n\
  --llm                     enable llm mode (default; required for gameplay)\n\
  --no-llm                  disable llm mode (observer/debug only; gameplay blocked)\n\
  --deployment-mode <mode>  trusted_local_only|hosted_public_join (default: {DEFAULT_DEPLOYMENT_MODE})\n\
  --auto-play               display synchronized service progress automatically (offline debug may advance locally)\n\
  --no-auto-play            pause automatic playback (does not pause canonical service execution)\n\
  --allow-debug-scenario    allow seeded debug scenarios such as llm_bootstrap, smelter_affordability, governance_vote_quote\n\
  --agent-chat-echo         accept provider-backed local QA chat with an echo event\n\
  --major-world-event-visibility <policy> explicit audience policy: unknown|public|restricted|denied (default: unknown)\n\
  --generated-world-dir <dir> initialize viewer from generated-world/generated-scenario-world and provenance\n\
  --provider-lineage-store <path> explicit durable provider lineage checkpoint (for formal/synthetic restart recovery)\n\
  --provider-bootstrap-authority <path> explicit JSON Runtime authority bundle; repeat per ProviderBacked agent\n\
  -h, --help                show help\n\n\
World service environment (required for formal/chain-linked mode):\n\
  OASIS7_WORLD_SERVICE_ENDPOINT, OASIS7_WORLD_SERVICE_PUBLIC_KEY,\n\
  OASIS7_WORLD_SERVICE_WORLD_ID, OASIS7_WORLD_SERVICE_GENESIS_DIGEST,\n\
  OASIS7_WORLD_SERVICE_SCOPE, OASIS7_WORLD_SERVICE_READ_PRIVATE_KEY\n\
Agent writes additionally require both OASIS7_WORLD_SERVICE_AGENT_PRIVATE_KEY\n\
  and OASIS7_WORLD_SERVICE_AGENT_DELEGATION_GENERATION; read identity never grants Agent write authority.\n\
{offline_help}\n\n\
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
        let config = load_provider_bootstrap_authorities(config, &[])
            .expect("a service Viewer without local authority may start");
        let path =
            unique_test_dir("service-bootstrap-rejected").join("missing-provider-authority.json");
        assert!(!path.exists());

        let error = load_provider_bootstrap_authorities(config, std::slice::from_ref(&path))
            .expect_err("service configuration must refuse local bootstrap");
        assert_eq!(
            error,
            "--provider-bootstrap-authority requires isolated offline Viewer mode"
        );
        assert!(!path.exists());
    }

    #[test]
    fn isolated_offline_viewer_still_loads_provider_bootstrap_authority() {
        let mut world = oasis7_runtime::World::new();
        world
            .bind_cognition_runtime("offline-world", "main", 0, None, "pending", 0)
            .unwrap();
        world.submit_action(oasis7_runtime::Action::RegisterAgent {
            agent_id: "agent-a".into(),
            pos: oasis7_simulator::GeoPos::new(0, 0, 0),
        });
        world.step().unwrap();
        world
            .install_test_provider_capability_fixture_without_cognition_balance("agent-a")
            .unwrap();
        let authority = world
            .test_provider_backed_bootstrap_authority("agent-a", "offline-provision", "fixture", 1)
            .unwrap();
        let dir = unique_test_dir("offline-bootstrap-authority");
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("provider-authority.json");
        std::fs::write(&path, serde_json::to_vec(&authority).unwrap()).unwrap();

        let offline = ServiceOptions {
            allow_debug_scenario: true,
            ..Default::default()
        }
        .configure(None, None)
        .unwrap();
        let (config, reader) = bind_viewer_service(
            ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal)
                .with_world_id("offline-world"),
            offline,
        );
        assert!(reader.is_none());
        assert_eq!(config.world_id, "offline-world");
        let config = load_provider_bootstrap_authorities(config, &[path])
            .expect("offline bootstrap authority must still be read and decoded");
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(config.provider_backed_bootstrap_authorities, [authority]);
    }

    pub(super) fn unique_test_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "oasis7-{label}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn writer_exit_code_depends_on_error_kind_only() {
        let lock = viewer_start_error(ViewerRuntimeLiveServerError::WorldWriterLock("busy".into()));
        assert_eq!(lock.exit_code(), 75);
        assert!(lock.to_string().contains("busy"));
        for message in [
            "legacy world writer lock unavailable: busy",
            "local world writer lock unavailable: busy",
        ] {
            let init = viewer_start_error(ViewerRuntimeLiveServerError::Init(message.into()));
            assert_eq!(init.exit_code(), 1);
            assert_eq!(LocalServerError::from(message.to_owned()).exit_code(), 1);
        }
    }

    #[test]
    fn gateway_modes_are_disjoint_and_diagnostics_are_loopback_only() {
        let plain = CliOptions::default();
        validate_mode(&plain, false).unwrap();
        assert!(validate_mode(&plain, true).is_err());
        let mut offline = CliOptions {
            allow_debug_scenario: true,
            ..plain
        };
        assert!(validate_mode(&offline, false).is_err());
        validate_mode(&offline, true).unwrap();
        offline.web_bind_addr = Some("[::]:8000".into());
        assert!(validate_mode(&offline, true).is_err());
        offline.web_bind_addr = None;
        offline.bind_addr = "0.0.0.0:9000".into();
        assert!(validate_mode(&offline, true).is_err());
    }

    #[test]
    fn only_hosted_service_sessions_can_bind_public_listeners() {
        use super::super::ViewerBuild;
        let mut options = CliOptions::default();
        assert!(validate_access(&options, false, ViewerBuild::HostedOnly).is_err());
        options.web_bind_addr = Some("[::]:8000".into());
        assert!(validate_mode(&options, false).is_err());
        options.web_bind_addr = None;
        options.bind_addr = "0.0.0.0:9000".into();
        assert!(validate_mode(&options, false).is_err());
        options.deployment_mode = "hosted_public_join".into();
        validate_mode(&options, false).unwrap();
        validate_access(&options, false, ViewerBuild::HostedOnly).unwrap();
        options.allow_debug_scenario = true;
        assert!(validate_mode(&options, true).is_err());
        assert!(validate_access(&options, true, ViewerBuild::HostedOnly).is_err());
    }

    #[test]
    fn parse_options_defaults() {
        let options = parse_options(std::iter::empty()).expect("defaults");
        assert_eq!(options.scenario, None);
        assert_eq!(options.bind_addr, DEFAULT_BIND);
        assert_eq!(options.web_bind_addr.as_deref(), Some(DEFAULT_WEB_BIND));
        assert!(options.llm_mode);
        assert_eq!(options.deployment_mode, DEFAULT_DEPLOYMENT_MODE);
        assert_eq!(
            options.major_world_event_visibility,
            MajorWorldEventVisibilityPermission::Unknown
        );
        assert!(options.auto_play);
        assert!(!options.allow_debug_scenario);
        assert_eq!(options.generated_world_dir, None);
        assert_eq!(options.provider_lineage_store, None);
        assert!(options.provider_backed_bootstrap_authority_paths.is_empty());
    }

    #[test]
    fn parse_options_reads_custom_values() {
        let options = parse_options(
            [
                "asteroid_fragment",
                "--bind",
                "127.0.0.1:6200",
                "--web-bind",
                "127.0.0.1:6300",
                "--llm",
                "--auto-play",
                "--allow-debug-scenario",
                "--agent-chat-echo",
                "--deployment-mode",
                "hosted_public_join",
                "--major-world-event-visibility",
                "restricted",
                "--provider-bootstrap-authority",
                "/var/lib/oasis7/provider-authority-agent-a.json",
            ]
            .into_iter(),
        )
        .expect("custom values");
        assert_eq!(
            options.scenario,
            Some(WorldScenario::AsteroidFragmentBootstrap)
        );
        assert_eq!(options.bind_addr, "127.0.0.1:6200");
        assert_eq!(options.web_bind_addr.as_deref(), Some("127.0.0.1:6300"));
        assert!(options.llm_mode);
        assert_eq!(options.deployment_mode, "hosted_public_join");
        assert!(options.auto_play);
        assert!(options.allow_debug_scenario);
        assert!(options.agent_chat_echo);
        assert_eq!(
            options.major_world_event_visibility,
            MajorWorldEventVisibilityPermission::Restricted
        );
        assert_eq!(options.generated_world_dir, None);
        assert_eq!(options.provider_lineage_store, None);
        assert_eq!(
            options.provider_backed_bootstrap_authority_paths,
            vec![PathBuf::from(
                "/var/lib/oasis7/provider-authority-agent-a.json"
            )]
        );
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
    fn parse_options_accepts_generated_world_dir_with_required_files() {
        let root = unique_test_dir("viewer-live-generated-world");
        std::fs::create_dir_all(root.join("generated-scenario-world")).expect("create sidecar dir");
        std::fs::write(
            root.join("generated-scenario-world").join("snapshot.json"),
            "{}",
        )
        .expect("write snapshot");
        std::fs::write(
            root.join("generated-scenario-world").join("journal.json"),
            "{}",
        )
        .expect("write journal");
        std::fs::write(root.join("world-generation-provenance.json"), "{}")
            .expect("write provenance");

        let options = parse_options(
            [
                "--generated-world-dir",
                root.to_str().expect("utf8 temp path"),
                "--no-web-bind",
            ]
            .into_iter(),
        )
        .expect("generated world dir");
        assert_eq!(options.generated_world_dir.as_deref(), Some(root.as_path()));
        assert_eq!(options.scenario, None);

        std::fs::remove_dir_all(root).expect("cleanup generated world fixture");
    }

    #[test]
    fn parse_options_rejects_generated_world_dir_with_scenario() {
        let root = unique_test_dir("viewer-live-generated-world-scenario");
        std::fs::create_dir_all(root.join("generated-scenario-world")).expect("create sidecar dir");
        std::fs::write(
            root.join("generated-scenario-world").join("snapshot.json"),
            "{}",
        )
        .expect("write snapshot");
        std::fs::write(
            root.join("generated-scenario-world").join("journal.json"),
            "{}",
        )
        .expect("write journal");
        std::fs::write(root.join("world-generation-provenance.json"), "{}")
            .expect("write provenance");

        let err = parse_options(
            [
                "minimal",
                "--generated-world-dir",
                root.to_str().expect("utf8 temp path"),
            ]
            .into_iter(),
        )
        .expect_err("generated world dir conflicts with scenario");
        assert!(err.contains("cannot be combined"));

        std::fs::remove_dir_all(root).expect("cleanup generated world fixture");
    }

    #[test]
    fn parse_options_rejects_generated_world_dir_missing_sidecar_files() {
        let root = unique_test_dir("viewer-live-generated-world-missing");
        std::fs::create_dir_all(&root).expect("create generated world dir");

        let err = parse_options(
            [
                "--generated-world-dir",
                root.to_str().expect("utf8 temp path"),
            ]
            .into_iter(),
        )
        .expect_err("missing sidecar files");
        assert!(err.contains("generated-scenario-world"));
        assert!(err.contains("snapshot.json"));

        std::fs::remove_dir_all(root).expect("cleanup generated world fixture");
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
            let err = parse_options(["--allow-debug-scenario", flag, "127.0.0.1:7123"].into_iter())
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
    fn parse_options_rejects_unknown_scenario() {
        let err = parse_options(["wat"].into_iter()).expect_err("unknown scenario");
        assert!(err.contains("unknown scenario"));
    }

    #[test]
    fn parse_options_enforces_explicit_opt_in_for_debug_scenarios() {
        for (raw_scenario, expected_err) in [
            ("llm_bootstrap", "seeded debug scenario"),
            ("smelter_affordability", "smelter_affordability"),
            ("governance_vote_quote", "governance_vote_quote"),
        ] {
            let err = parse_options([raw_scenario].into_iter())
                .expect_err("debug scenario requires an explicit opt-in");
            assert!(err.contains(expected_err), "{err}");
            assert!(err.contains("--allow-debug-scenario"), "{err}");
        }

        let smelter =
            parse_options(["smelter_affordability", "--allow-debug-scenario"].into_iter())
                .expect("smelter debug scenario opt-in");
        assert_eq!(
            smelter.debug_scenario,
            Some(DebugScenario::SmelterAffordability)
        );
        assert!(smelter.allow_debug_scenario);

        let llm = parse_options(["llm_bootstrap", "--allow-debug-scenario"].into_iter())
            .expect("llm_bootstrap debug scenario opt-in");
        assert_eq!(llm.scenario, Some(WorldScenario::LlmBootstrap));
        assert!(llm.allow_debug_scenario);
    }

    #[test]
    fn governance_vote_quote_debug_scenario_opens_one_deterministic_unvoted_proposal() {
        let options = parse_options(
            [
                "governance_vote_quote",
                "--allow-debug-scenario",
                "--no-web-bind",
                "--no-auto-play",
            ]
            .into_iter(),
        )
        .expect("debug scenario opt-in");
        assert_eq!(
            options.debug_scenario,
            Some(DebugScenario::GovernanceVoteQuote)
        );

        initialize_viewer_server(&options).expect("initialize debug viewer");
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
