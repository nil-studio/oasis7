//! Local WorldService owns persistence. The separate browser bridge is only a client.
use super::*;
use managed_local_server::{ManagedLocalError, ManagedLocalPin, ManagedLocalServer};
use oasis7_game_client::{
    read_projection::WorldReadProjectionV1,
    remote_world_service::{RemoteWorldServiceReader, WorldServiceClientConfig},
};

pub(super) const BUSY: &str = "local world is open in another writer";
const ROOT: &str = "OASIS7_LOCAL_WORLD_DIR";
const CONFIG: &str = "OASIS7_LOCAL_NODE_CONFIG";

pub(super) enum Writer {
    Local(ManagedLocalServer),
    External,
}

impl Writer {
    pub(super) fn child(&mut self) -> Option<&mut Child> {
        match self {
            Self::Local(server) => Some(server.child_mut()),
            Self::External => None,
        }
    }
}

pub(super) fn launch_options(args: &[String]) -> Result<CliOptions, String> {
    if !cfg!(feature = "test_tier_required")
        && args
            .iter()
            .any(|arg| arg.starts_with("--local-test-provider-"))
    {
        return Err("Hosted local-mock funding requires a binary built with feature test_tier_required (standalone chain runtime only; Launcher no longer starts it)".into());
    }
    let provisioned = match (env::var_os(ROOT), env::var_os(CONFIG)) {
        (None, None) => false,
        (Some(_), Some(_)) => true,
        _ => return Err(format!("set both {ROOT} and {CONFIG} for a local world")),
    };
    route_options(
        args,
        provisioned,
        env::var("OASIS7_LOCAL_NODE_ID").ok(),
        env::var_os("OASIS7_WORLD_SERVICE_ENDPOINT").is_some(),
    )
}

fn route_options(
    args: &[String],
    provisioned: bool,
    node_id: Option<String>,
    external_service: bool,
) -> Result<CliOptions, String> {
    let mut defaults = Vec::new();
    if provisioned {
        // The two operator-owned paths select the local profile. Never reinterpret
        // an explicit deployment or let a generated node ID open an existing world.
        if !args.iter().any(|a| a == "--deployment-mode") {
            defaults.extend([
                "--allow-trusted-local-playtest",
                "--deployment-mode",
                "trusted_local_only",
            ]);
        }
        if !args.iter().any(|a| a == "--chain-node-id") {
            defaults.extend([
                "--chain-node-id",
                node_id.as_deref().ok_or(
                    "set OASIS7_LOCAL_NODE_ID or --chain-node-id to the provisioned node ID",
                )?,
            ]);
        }
    }
    let mut options = parse_options(defaults.into_iter().chain(args.iter().map(String::as_str)))?;
    if provisioned {
        check_options(&options)?;
        options.managed_local = true;
    } else {
        if options.chain_node_id.is_some() || options.chain_world_id.is_some() {
            return Err("node and world pins require a provisioned managed local world".into());
        }
        let offline = options.allow_debug_scenario || !options.generated_world_dir.is_empty();
        if external_service {
            if offline || !options.scenario.is_empty() {
                return Err(
                    "offline diagnostics require a launch without World Service configuration"
                        .into(),
                );
            }
        } else if viewer_deployment_mode_from_options(&options) != DeploymentMode::TrustedLocalOnly
        {
            return Err("hosted launch requires authenticated World Service configuration".into());
        } else if !options.allow_debug_scenario {
            return Err(format!(
                "standalone local launch requires an initialized managed world; set {ROOT} and {CONFIG}. For isolated offline diagnostics, use --allow-debug-scenario"
            ));
        }
    }
    Ok(options)
}

fn compatible_local_options(options: &CliOptions) -> bool {
    !options.disable_managed_local
        && viewer_deployment_mode_from_options(options) == DeploymentMode::TrustedLocalOnly
        && !options.allow_debug_scenario
        && options.scenario.is_empty()
        && options.generated_world_dir.is_empty()
        && options.provider_lineage_store.is_empty()
}

pub(super) fn start(options: &CliOptions, trace: &str) -> Result<(Writer, Child), String> {
    if options.managed_local {
        return managed(options, trace);
    }
    let viewer = runtime_paths::resolve_local_server_binary()?;
    Ok((
        Writer::External,
        spawn_viewer_profile(&viewer, options, trace)?,
    ))
}

fn check_options(options: &CliOptions) -> Result<(), String> {
    if !compatible_local_options(options) {
        return Err("managed world requires a dedicated trusted local deployment without external chain, debug or provider bootstrap options".into());
    }
    for bind in [&options.live_bind, &options.web_bind] {
        if !bind
            .parse::<std::net::SocketAddr>()
            .is_ok_and(|addr| addr.ip().is_loopback() && addr.port() != 0)
        {
            return Err("managed viewer requires numeric loopback listeners".into());
        }
    }
    if !options
        .viewer_host
        .parse::<std::net::IpAddr>()
        .is_ok_and(|ip| ip.is_loopback())
    {
        return Err("managed static viewer requires numeric loopback host".into());
    }
    Ok(())
}

fn required_path(name: &str) -> Result<PathBuf, String> {
    env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| format!("set {name} to an absolute path for an initialized local world"))
}

#[derive(serde::Deserialize)]
struct PublicPins {
    world: oasis7_client_api::world_service::WorldIdentity,
    service_public_key: String,
}

fn verify_pins(
    pins: PublicPins,
    config: &WorldServiceClientConfig,
    options: &CliOptions,
) -> Result<ManagedLocalPin, String> {
    if config.expected_world != pins.world
        || config.trusted_service_public_key != pins.service_public_key
        || options
            .chain_world_id
            .as_ref()
            .is_some_and(|id| id != &pins.world.world_id)
    {
        return Err("local world does not match configured service identity".into());
    }
    let mut bytes = [0; 32];
    hex::decode_to_slice(&pins.service_public_key, &mut bytes)
        .map_err(|_| "invalid service key encoding")?;
    let key = ed25519_dalek::VerifyingKey::from_bytes(&bytes).map_err(|_| "invalid service key")?;
    ManagedLocalPin::new(pins.world, key)
}

fn managed(options: &CliOptions, trace: &str) -> Result<(Writer, Child), String> {
    check_options(options)?;
    let root = required_path(ROOT)?;
    let node = required_path(CONFIG)?;
    let mut config = WorldServiceClientConfig::from_env()?
        .ok_or("load the initialized World's private/viewer.env before launching")?;
    let file = std::fs::File::open(root.join("viewer.public.json"))
        .map_err(|e| format!("open provisioned local viewer pins: {e}"))?;
    if file.metadata().map_err(|e| e.to_string())?.len() > 65536 {
        return Err("oversized local viewer pins".into());
    }
    let pins =
        serde_json::from_reader(file.take(65537)).map_err(|_| "invalid local viewer pins")?;
    let pin = verify_pins(pins, &config, options)?;
    let binary = runtime_paths::resolve_local_server_binary()?;
    let server = ManagedLocalServer::spawn(
        &binary,
        &root,
        &pin,
        options
            .chain_node_id
            .as_deref()
            .ok_or("set OASIS7_LOCAL_NODE_ID or --chain-node-id to the provisioned node ID")?,
        &node,
        Duration::from_secs(60),
    )
    .map_err(|e| match e {
        ManagedLocalError::WriterBusy => BUSY.to_owned(),
        ManagedLocalError::Startup(reason) => format!("local world startup failed: {reason}"),
    })?;
    let agent_scope = config.scope_id.starts_with("agent:");
    config.endpoint = server.origin.endpoint.clone();
    // Authenticate the actual listener before opening the browser transport.
    RemoteWorldServiceReader::<WorldReadProjectionV1>::new(config)
        .and_then(|client| client.describe())
        .map_err(|e| format!("authenticate local world: {e}"))?;
    let mut bridge = viewer_live_command::managed_bridge_command(&binary, options);
    if agent_scope {
        bridge.arg("--game-api-read");
    }
    // Refuse already occupied ports before probing downstream readiness.
    let live = TcpListener::bind(&options.live_bind)
        .map_err(|e| format!("local live bind unavailable: {e}"))?;
    let web = TcpListener::bind(&options.web_bind)
        .map_err(|e| format!("local web bind unavailable: {e}"))?;
    drop((live, web));
    let child = bridge
        .stdin(process::Stdio::piped())
        .env(TRACE_SESSION_ID_ENV, trace)
        .env_remove(ROOT)
        .env_remove(CONFIG)
        .env("OASIS7_WORLD_SERVICE_ENDPOINT", &server.origin.endpoint)
        .env(
            "OASIS7_WORLD_SERVICE_WORLD_ID",
            &server.origin.world.world_id,
        )
        .env(
            "OASIS7_WORLD_SERVICE_GENESIS_DIGEST",
            &server.origin.world.genesis_digest,
        )
        .env(
            "OASIS7_WORLD_SERVICE_PUBLIC_KEY",
            hex::encode(server.origin.service_public_key),
        )
        .spawn()
        .map_err(|e| format!("start authenticated viewer bridge: {e}"))?;
    Ok((Writer::Local(server), child))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local() -> CliOptions {
        CliOptions {
            deployment_mode: "trusted_local_only".into(),
            allow_trusted_local_playtest: true,
            ..CliOptions::default()
        }
    }

    #[test]
    fn provisioned_default_requires_no_deployment_or_binary_switch() {
        let node = Some("local-node".to_owned());
        let options = route_options(&[], true, node.clone(), false).unwrap();
        assert_eq!(options.chain_node_id.as_deref(), Some("local-node"));
        assert!(options.managed_local);
        assert!(route_options(&[], true, None, false).is_err());
        for conflict in [
            vec!["--deployment-mode".into(), "hosted_public_join".into()],
            vec!["--chain-disable".into()],
            vec!["--web-bind".into(), "0.0.0.0:5011".into()],
            vec!["--allow-debug-scenario".into()],
        ] {
            assert!(route_options(&conflict, true, node.clone(), false).is_err());
        }
        assert!(route_options(&[], false, None, false).is_err());
        assert!(!compatible_local_options(&CliOptions {
            disable_managed_local: true,
            ..local()
        }));
        assert!(!compatible_local_options(&CliOptions {
            allow_debug_scenario: true,
            ..local()
        }));
    }

    #[test]
    fn unprovisioned_local_launch_requires_an_explicit_compatibility_path() {
        let args = [
            "--allow-trusted-local-playtest",
            "--deployment-mode",
            "trusted_local_only",
        ]
        .map(str::to_owned);
        let Err(error) = route_options(&args, false, None, false) else {
            panic!("ordinary local startup must require a managed world");
        };
        assert!(error.contains(ROOT) && error.contains(CONFIG));

        let external: Vec<_> = args
            .iter()
            .cloned()
            .chain(["--provider-lineage-store".into(), "lineage.json".into()])
            .collect();
        let external = route_options(&external, false, None, true).unwrap();
        assert!(!external.managed_local);
        assert_eq!(external.provider_lineage_store, "lineage.json");
        let offline: Vec<_> = args
            .into_iter()
            .chain(["--allow-debug-scenario".into()])
            .collect();
        assert!(route_options(&offline, false, None, true).is_err());
        let options = route_options(&offline, false, None, false).unwrap();
        assert!(!options.managed_local);
        let binary = Path::new("oasis7_local_server");
        let command = build_viewer_profile_command(binary, &options, false, false);
        assert_eq!(command.get_program(), binary.as_os_str());
        assert_eq!(command.get_args().next().unwrap(), "--profile=viewer");
    }

    #[test]
    fn managed_client_has_no_writer_or_bootstrap_arguments() {
        let options = local();
        check_options(&options).unwrap();
        let command =
            viewer_live_command::managed_bridge_command(Path::new("oasis7_local_server"), &options);
        let args: Vec<_> = command
            .get_args()
            .map(|arg| arg.to_str().unwrap())
            .collect();
        assert_eq!(args[0], "--profile=viewer-bridge");
        assert!(args.contains(&"--web-bind") && args.contains(&"--bind"));
        assert!(args.contains(&"--chain-link-policy"));
        assert!(!args.iter().any(|arg| arg == &"--chain-status-bind"
            || arg.contains("world-dir")
            || arg.contains("node-config")));
        for invalid in [
            CliOptions {
                disable_managed_local: true,
                ..local()
            },
            CliOptions {
                allow_debug_scenario: true,
                ..local()
            },
            CliOptions {
                web_bind: "0.0.0.0:5011".into(),
                ..local()
            },
            CliOptions {
                viewer_host: "0.0.0.0".into(),
                ..local()
            },
            CliOptions {
                deployment_mode: "hosted_public_join".into(),
                ..local()
            },
        ] {
            assert!(check_options(&invalid).is_err());
        }
    }

    #[test]
    fn provisioned_pins_must_match_independent_viewer_and_requested_world() {
        use oasis7_client_api::world_service::WorldIdentity;
        let key = ed25519_dalek::SigningKey::from_bytes(&[9; 32]);
        let pins = || PublicPins {
            world: WorldIdentity {
                world_id: "local".into(),
                genesis_digest: "genesis".into(),
            },
            service_public_key: hex::encode(key.verifying_key().to_bytes()),
        };
        let mut config = WorldServiceClientConfig {
            expected_world: pins().world,
            trusted_service_public_key: pins().service_public_key,
            formal_read_trust: None,
            endpoint: "http://127.0.0.1:1".into(),
            scope_id: "public".into(),
            read_private_key_hex: "03".repeat(32),
            timeout: Duration::from_secs(1),
            max_response_bytes: 4096,
        };
        verify_pins(pins(), &config, &local()).unwrap();
        let mut other = local();
        other.chain_world_id = Some("other".into());
        assert!(verify_pins(pins(), &config, &other).is_err());
        config.expected_world.genesis_digest.push('x');
        assert!(verify_pins(pins(), &config, &local()).is_err());
        config.expected_world = pins().world;
        config.trusted_service_public_key = "00".repeat(32);
        assert!(verify_pins(pins(), &config, &local()).is_err());
    }
}
