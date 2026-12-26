use super::*;
use oasis7_agent_api::world_scenario::is_debug_world_scenario;

pub(super) fn validate_chain_node_id(id: &str) -> Result<(), String> {
    if id.is_empty()
        || id.trim() != id
        || matches!(id, "." | "..")
        || id.contains('/')
        || id.contains('\\')
        || !std::path::Path::new(id)
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
        || id.contains(':')
        || id.chars().any(char::is_control)
    {
        return Err("--chain-node-id requires a safe single path component".into());
    }
    Ok(())
}

pub(super) fn parse_options<'a>(args: impl Iterator<Item = &'a str>) -> Result<CliOptions, String> {
    let mut options = CliOptions::default();
    let mut iter = args.peekable();

    while let Some(arg) = iter.next() {
        match arg {
            "--deployment-mode" => {
                options.deployment_mode = parse_required_value(&mut iter, "--deployment-mode")?;
            }
            "--allow-trusted-local-playtest" => {
                options.allow_trusted_local_playtest = true;
            }
            "--scenario" => {
                options.scenario = parse_required_value(&mut iter, "--scenario")?;
            }
            "--generated-world-dir" => {
                options.generated_world_dir =
                    parse_required_value(&mut iter, "--generated-world-dir")?;
            }
            "--provider-lineage-store" => {
                options.provider_lineage_store =
                    parse_required_value(&mut iter, "--provider-lineage-store")?;
            }
            "--live-bind" => {
                options.live_bind = parse_required_value(&mut iter, "--live-bind")?;
            }
            "--web-bind" => {
                options.web_bind = parse_required_value(&mut iter, "--web-bind")?;
            }
            "--viewer-host" => {
                options.viewer_host = parse_required_value(&mut iter, "--viewer-host")?;
            }
            "--viewer-port" => {
                let raw = parse_required_value(&mut iter, "--viewer-port")?;
                options.viewer_port = raw.parse::<u16>().map_err(|_| {
                    format!("--viewer-port must be an integer in 1..=65535, got `{raw}`")
                })?;
                if options.viewer_port == 0 {
                    return Err("--viewer-port must be in 1..=65535".to_string());
                }
            }
            "--viewer-static-dir" => {
                options.viewer_static_dir = parse_required_value(&mut iter, "--viewer-static-dir")?;
            }
            "--with-llm" => {
                options.with_llm = true;
            }
            "--game-api-read" => options.game_api_read = true,
            "--auto-play" => {
                options.auto_play = true;
            }
            "--no-auto-play" => {
                options.auto_play = false;
            }
            "--agent-decision-source" => {
                options.agent_decision_source =
                    parse_provider_selection(&mut iter, "--agent-decision-source")?;
            }
            "--agent-provider-backend" => {
                options.agent_provider_backend =
                    parse_provider_selection(&mut iter, "--agent-provider-backend")?;
            }
            "--agent-provider-contract" => {
                options.agent_provider_contract =
                    parse_provider_selection(&mut iter, "--agent-provider-contract")?;
            }
            "--agent-provider-transport" => {
                options.agent_provider_transport =
                    parse_provider_selection(&mut iter, "--agent-provider-transport")?;
            }
            "--agent-provider-url" => {
                options.agent_provider_url =
                    parse_required_value(&mut iter, "--agent-provider-url")?;
            }
            "--agent-provider-auth-token" => {
                options.agent_provider_auth_token =
                    parse_required_value(&mut iter, "--agent-provider-auth-token")?;
            }
            "--agent-provider-connect-timeout-ms" => {
                let raw = parse_required_value(&mut iter, "--agent-provider-connect-timeout-ms")?;
                options.agent_provider_connect_timeout_ms = raw.parse::<u64>().map_err(|_| {
                    format!("--agent-provider-connect-timeout-ms must be a positive integer, got `{raw}`")
                })?;
                if options.agent_provider_connect_timeout_ms == 0 {
                    return Err(
                        "--agent-provider-connect-timeout-ms must be a positive integer"
                            .to_string(),
                    );
                }
            }
            "--agent-provider-profile" => {
                options.agent_provider_profile =
                    parse_required_value(&mut iter, "--agent-provider-profile")?;
            }
            "--agent-execution-lane" => {
                let raw = parse_required_value(&mut iter, "--agent-execution-lane")?;
                options.agent_execution_lane = ProviderExecutionMode::parse(raw.as_str())
                    .ok_or_else(|| {
                        format!(
                            "--agent-execution-lane must be one of player_parity or headless_agent, got `{raw}`"
                        )
                    })?;
            }
            "--no-open-browser" => {
                options.open_browser = false;
            }
            "--chain-disable" => options.disable_managed_local = true,
            "--chain-node-id" => {
                let id = iter
                    .next()
                    .filter(|value| !value.starts_with("--"))
                    .ok_or("--chain-node-id requires a value")?;
                validate_chain_node_id(id)?;
                options.chain_node_id = Some(id.to_owned());
            }
            "--chain-world-id" => {
                options.chain_world_id = Some(parse_required_value(&mut iter, "--chain-world-id")?);
            }
            "--major-world-event-visibility" => {
                let value = parse_required_value(&mut iter, "--major-world-event-visibility")?;
                options.major_world_event_visibility =
                    MajorWorldEventVisibilityPermission::parse_cli_flag(&value)?;
            }
            "--enable-log-download" => {
                options.log_download.enabled = true;
            }
            "--disable-log-download" => {
                options.log_download.enabled = false;
            }
            "--log-download-config" => {
                let raw = parse_required_value(&mut iter, "--log-download-config")?;
                options.log_download.config_path = Some(PathBuf::from(raw));
            }
            "--log-download-rate-per-10m" => {
                let raw = parse_required_value(&mut iter, "--log-download-rate-per-10m")?;
                let parsed = raw.parse::<u32>().map_err(|_| {
                    format!(
                        "--log-download-rate-per-10m must be an integer in 1..={}, got `{raw}`",
                        ops_log_download::MAX_RATE_PER_10M
                    )
                })?;
                if !(1..=ops_log_download::MAX_RATE_PER_10M).contains(&parsed) {
                    return Err(format!(
                        "--log-download-rate-per-10m must be in 1..={}",
                        ops_log_download::MAX_RATE_PER_10M
                    ));
                }
                options.log_download.rate_per_10m = parsed;
            }
            "--log-download-max-raw-mib" => {
                let raw = parse_required_value(&mut iter, "--log-download-max-raw-mib")?;
                let parsed = raw.parse::<u32>().map_err(|_| {
                    format!(
                        "--log-download-max-raw-mib must be an integer in 1..={}, got `{raw}`",
                        ops_log_download::MAX_BUNDLE_RAW_MIB
                    )
                })?;
                if !(1..=ops_log_download::MAX_BUNDLE_RAW_MIB).contains(&parsed) {
                    return Err(format!(
                        "--log-download-max-raw-mib must be in 1..={}",
                        ops_log_download::MAX_BUNDLE_RAW_MIB
                    ));
                }
                options.log_download.max_raw_mib = parsed;
            }
            retired
                if retired.starts_with("--chain-")
                    || retired.starts_with("--local-test-provider-")
                    || retired == "--provider-bootstrap-authority" =>
            {
                return Err(format!(
                    "{retired} is no longer accepted by Launcher; configure the World Service separately"
                ));
            }
            _ => return Err(format!("unknown option: {arg}")),
        }
    }

    let _ = parse_host_port(options.live_bind.as_str(), "--live-bind")?;
    let _ = parse_host_port(options.web_bind.as_str(), "--web-bind")?;
    validate_generated_world_options(&options)?;
    validate_debug_scenario_guardrail(&options)?;
    if options.allow_trusted_local_playtest {
        DeploymentMode::parse(options.deployment_mode.as_str(), "--deployment-mode")?;
    } else {
        DeploymentMode::parse_user_facing(options.deployment_mode.as_str(), "--deployment-mode")?;
    }
    validate_agent_decision_source(options.agent_decision_source.as_str())?;
    if options.agent_decision_source == PROVIDER_BACKED_DECISION_SOURCE {
        validate_agent_provider_backend(options.agent_provider_backend.as_str())?;
        validate_agent_provider_contract(options.agent_provider_contract.as_str())?;
        validate_agent_provider_transport(options.agent_provider_transport.as_str())?;
        if options.agent_provider_url.trim().is_empty() {
            return Err("--agent-provider-url requires a non-empty value".to_string());
        }
        if options.agent_provider_profile.trim().is_empty() {
            return Err("--agent-provider-profile requires a non-empty value".to_string());
        }
    }
    normalize_http_target(
        options.viewer_host.as_str(),
        options.viewer_port,
        "viewer host/port",
    )?;
    Ok(options)
}

fn parse_provider_selection<'a>(
    iter: &mut std::iter::Peekable<impl Iterator<Item = &'a str>>,
    option: &str,
) -> Result<String, String> {
    let value = parse_required_value(iter, option)?;
    if matches!(
        value.trim(),
        "agent_direct_connect" | "provider_loopback_http"
    ) {
        return Err(format!(
            "{option} no longer accepts the provider alias `{value}`"
        ));
    }
    Ok(value)
}

fn validate_generated_world_options(options: &CliOptions) -> Result<(), String> {
    let generated_world_dir = options.generated_world_dir.trim();
    if generated_world_dir.is_empty() {
        return Ok(());
    }
    if !options.scenario.trim().is_empty() {
        return Err(
            "`--generated-world-dir` cannot be combined with `--scenario`; generated map sidecar is the viewer world source"
                .to_string(),
        );
    }
    let root = Path::new(generated_world_dir);
    for required in [
        root.join("generated-scenario-world").join("snapshot.json"),
        root.join("generated-scenario-world").join("journal.json"),
        root.join("world-generation-provenance.json"),
    ] {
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
    let scenario = options.scenario.trim();
    if scenario.is_empty() {
        return Ok(());
    }
    if is_debug_world_scenario(scenario) {
        return Err(
            "`llm_bootstrap` is a seeded debug/LLM scenario, not a normal playtest or testnet entry; \
omit `--scenario` and connect to an authenticated World Service or managed local world"
                .to_string(),
        );
    }
    Ok(())
}

pub(super) fn viewer_deployment_mode_from_options(options: &CliOptions) -> DeploymentMode {
    DeploymentMode::parse(options.deployment_mode.as_str(), "deployment_mode")
        .unwrap_or(DeploymentMode::HostedPublicJoin)
}

pub(super) fn uses_provider_http_transport(options: &CliOptions) -> bool {
    options.agent_decision_source == PROVIDER_BACKED_DECISION_SOURCE
        && matches!(
            options.agent_provider_backend.as_str(),
            LOCAL_BRIDGE_PROVIDER_BACKEND | LOCAL_MOCK_PROVIDER_BACKEND
        )
        && options.agent_provider_contract == WORLDSIM_PROVIDER_CONTRACT
        && matches!(
            options.agent_provider_transport.as_str(),
            LOOPBACK_HTTP_PROVIDER_TRANSPORT | REMOTE_HTTPS_PROVIDER_TRANSPORT
        )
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

pub(super) fn parse_host_port(raw: &str, label: &str) -> Result<(String, u16), String> {
    let trimmed = raw.trim();
    let (host_raw, port_text) = if let Some(rest) = trimmed.strip_prefix('[') {
        let (host, remainder) = rest
            .split_once(']')
            .ok_or_else(|| format!("{label} IPv6 host must be in [addr]:port format"))?;
        let port_text = remainder
            .strip_prefix(':')
            .ok_or_else(|| format!("{label} must be in <host:port> format"))?;
        (host, port_text)
    } else {
        let (host, port_text) = trimmed
            .rsplit_once(':')
            .ok_or_else(|| format!("{label} must be in <host:port> format"))?;
        if host.contains(':') {
            return Err(format!("{label} IPv6 host must be wrapped in []"));
        }
        (host, port_text)
    };
    let host = host_raw.trim();
    if host.trim().is_empty() {
        return Err(format!("{label} host cannot be empty"));
    }
    let port = port_text
        .parse::<u16>()
        .map_err(|_| format!("{label} port must be an integer in 1..=65535"))?;
    if port == 0 {
        return Err(format!("{label} port must be in 1..=65535"));
    }
    Ok((host.trim().to_string(), port))
}

pub(super) fn major_world_event_visibility_as_str(
    visibility: MajorWorldEventVisibilityPermission,
) -> &'static str {
    match visibility {
        MajorWorldEventVisibilityPermission::Unknown => "unknown",
        MajorWorldEventVisibilityPermission::Public => "public",
        MajorWorldEventVisibilityPermission::Restricted => "restricted",
        MajorWorldEventVisibilityPermission::Denied => "denied",
    }
}

pub(super) fn print_help() {
    println!(
        "Usage: oasis7_game_launcher [options]\n\n\
Start player stack with one command:\n\
- provisioned Linux world: start one Stage S1 HTTPS gateway for the browser and writer\n\
- hosted and external deployments use the Launcher-managed oasis7_session_worker\n\
- external service mode also starts the built-in static web server\n\
- print URL and optionally open browser\n\n\
Options:\n\
  --deployment-mode <mode>    hosted_public_join (default: {DEFAULT_DEPLOYMENT_MODE})\n\
  --allow-trusted-local-playtest
                              Internal-only: allow --deployment-mode trusted_local_only for local playtest stacks\n\
  Default local entry: set OASIS7_LOCAL_WORLD_DIR and OASIS7_LOCAL_NODE_CONFIG to absolute paths,
  using the private directory and gateway.json created by provision-local-gateway.py.
  Set OASIS7_LOCAL_NODE_ID (or --chain-node-id) and trust local-ca.pem in the browser profile.
  First launch binds this browser via the private enroll.url. Leave external service variables unset.
  OASIS7_LOCAL_SERVER_BIN overrides the managed oasis7_local_server.
  OASIS7_SESSION_WORKER_BIN selects an absolute session worker path for external service sessions.

  --scenario <name>            optional debug scenario; default uses formal release fixed world\n\
  --generated-world-dir <dir>  generated-world root with generated-scenario-world sidecar\n\
  --live-bind <host:port>      live protocol bind (default: {DEFAULT_LIVE_BIND})\n\
  --web-bind <host:port>       web bridge bind (default: {DEFAULT_WEB_BIND})\n\
  --viewer-host <host>         web viewer host (default: {DEFAULT_VIEWER_HOST})\n\
  --viewer-port <port>         web viewer port (default: {DEFAULT_VIEWER_PORT})\n\
  --viewer-static-dir <path>   prebuilt web asset dir (default: {DEFAULT_VIEWER_STATIC_DIR})\n\
  --chain-disable              refuse managed local startup\n\
  --chain-node-id <id>         provisioned managed local node ID\n\
  --chain-world-id <id>        optional managed local world identity pin\n\
  --major-world-event-visibility <policy> unknown|public|restricted|denied\n\
  --with-llm                   enable llm mode (default; required for gameplay)\n\
  --game-api-read              signed external service reads on a loopback web listener\n\
  --auto-play                  start gameplay/world progression on connect (default)\n\
  --no-auto-play               keep gameplay/world paused until explicit Play actions\n\
  --provider-lineage-store <path>\n\
                               explicit durable provider lineage checkpoint for formal/synthetic restart recovery\n\
  --agent-decision-source <src>\n\
                               agent decision source: provider_backed\n\
  --agent-provider-backend <id>\n\
                               provider backend: provider_local_bridge (default when provider_backed)\n\
  --agent-provider-contract <id>\n\
                               provider contract: worldsim_provider_v1 (default when provider_backed)\n\
  --agent-provider-transport <id>\n\
                               provider transport: loopback_http (default when provider_backed)\n\
  --agent-provider-url <url>   provider URL (default: {DEFAULT_AGENT_PROVIDER_URL})\n\
  --agent-provider-auth-token <tok>\n\
                               provider bearer token\n\
  --agent-provider-connect-timeout-ms <ms>\n\
                               provider connect timeout ms (default: {DEFAULT_AGENT_PROVIDER_CONNECT_TIMEOUT_MS})\n\
  --agent-provider-profile <id>\n\
                               provider profile (default: {DEFAULT_AGENT_PROVIDER_PROFILE})\n\
  --agent-execution-lane <mode>\n\
                               execution lane: player_parity|headless_agent (default: headless_agent)\n\
  --no-open-browser            do not auto open browser\n\
  --enable-log-download        enable diagnostic log export routes (/api/ops/logs/*; default: on)\n\
  --disable-log-download       disable diagnostic log export routes (/api/ops/logs/* return 404)\n\
  --log-download-config <path> optional JSON source binding override for diagnostic log export\n\
  --log-download-rate-per-10m <n>\n\
                               max diagnostic log downloads per 10m (default: {log_rate})\n\
  --log-download-max-raw-mib <mib>\n\
                               max raw uncompressed log MiB per bundle (default: {log_mib})\n\
  -h, --help                   show help\n\n\
Env:\n\
  OASIS7_GAME_STATIC_DIR              override default viewer static dir when --viewer-static-dir is omitted\n\
  {log_env}   optional 64-hex SHA-256 of operator Bearer token for /api/ops/logs/*",
        log_rate = ops_log_download::DEFAULT_RATE_PER_10M,
        log_mib = ops_log_download::DEFAULT_MAX_RAW_MIB,
        log_env = ops_log_download::LOG_DOWNLOAD_TOKEN_SHA256_ENV,
    );
}
